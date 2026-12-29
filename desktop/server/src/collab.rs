//! Live editing: the sync service protocol the editor speaks, over the Loro documents in the
//! store. What friends change arrives in the store and goes to the open editor the same way.
//!
//! Messages are Bebop unions (`[length u32][kind u8][fields]`), each websocket frame led by one
//! byte saying whether it is the last of its message.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use cowork_core::Origin;
use loro::{ExportMode, LoroDoc, VersionVector};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::data::Data;
use crate::documents::ensure_content;
use crate::items::content_id;
use crate::{Fail, Shared};

const MAX_CHUNK: usize = 900_000;
/// The longest message taken from the page.
const MAX_MESSAGE: usize = 64 << 20;

/// Who is where in each open document: relayed between this app's windows, never stored.
#[derive(Default)]
pub struct Rooms(Mutex<HashMap<String, broadcast::Sender<(u64, Arc<Vec<u8>>)>>>);

impl Rooms {
    fn join(&self, id: &str) -> broadcast::Sender<(u64, Arc<Vec<u8>>)> {
        let mut rooms = self.0.lock().unwrap();
        rooms.entry(id.to_owned()).or_insert_with(|| broadcast::channel(256).0).clone()
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u32(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize)
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()?;
        self.take(n)
    }
}

#[derive(Debug)]
enum FromPeer<'a> {
    Update { updates: Vec<&'a [u8]>, id: &'a str },
    Awareness(&'a [u8]),
    RequestSince(&'a [u8]),
    RequestSnapshot,
    Other,
}

fn decode(message: &[u8]) -> Option<FromPeer<'_>> {
    let mut reader = Reader(message);
    let _length = reader.u32()?;
    let kind = *reader.take(1)?.first()?;
    Some(match kind {
        // 6 is an update carrying only comment marks; here both come from the person themself.
        1 | 6 => {
            let count = reader.u32()?;
            let updates = (0..count).map(|_| reader.bytes()).collect::<Option<Vec<_>>>()?;
            let id = std::str::from_utf8(reader.bytes()?).ok()?;
            FromPeer::Update { updates, id }
        }
        2 => FromPeer::Awareness(reader.bytes()?),
        3 => FromPeer::RequestSince(reader.bytes()?),
        4 => FromPeer::RequestSnapshot,
        _ => FromPeer::Other,
    })
}

/// A `FromRemote` union holding byte fields.
fn encode(kind: u8, fields: &[&[u8]]) -> Vec<u8> {
    let length: usize = fields.iter().map(|f| f.len() + 4).sum();
    let mut out = Vec::with_capacity(5 + length);
    out.extend_from_slice(&(length as u32).to_le_bytes());
    out.push(kind);
    for field in fields {
        out.extend_from_slice(&(field.len() as u32).to_le_bytes());
        out.extend_from_slice(field);
    }
    out
}

fn initial(snapshot: &[u8], awareness: &[u8]) -> Vec<u8> {
    encode(1, &[snapshot, awareness])
}

async fn send(socket: &mut WebSocket, message: Vec<u8>) -> bool {
    let mut chunks = message.chunks(MAX_CHUNK).peekable();
    while let Some(chunk) = chunks.next() {
        let mut frame = Vec::with_capacity(chunk.len() + 1);
        frame.push(u8::from(chunks.peek().is_none()));
        frame.extend_from_slice(chunk);
        if socket.send(Message::Binary(frame.into())).await.is_err() {
            return false;
        }
    }
    true
}

/// The document an editor's session is about. Its text lives beside it in `<id>-c`.
fn session(data: &Data, id: &str) -> Option<String> {
    ensure_content(data, id).ok()
}

fn version(data: &Data, content: &str) -> VersionVector {
    data.store.read(content, LoroDoc::oplog_vv).unwrap_or_default()
}

/// Marks the item as changed, at most every few seconds while somebody types.
fn touch(data: &Data, id: &str) {
    if let Some(item) = data.item(id)
        && cowork_core::now_ms().saturating_sub(item.updated()) > 5_000
    {
        let _ = data.update(id, json!({}));
    }
}

async fn serve(server: Shared, id: String, content: String, mut socket: WebSocket) {
    static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let me = CONNECTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let data = &server.data;
    let mut changes = data.store.subscribe();
    let room = server.rooms.join(&content);
    let mut others = room.subscribe();
    // What the editor has; empty until the document has something to start from.
    let mut theirs = VersionVector::new();
    let mut started = false;
    let mut partial = Vec::new();

    macro_rules! catch_up {
        () => {{
            let now = version(data, &content);
            if !started && !now.is_empty() {
                let Ok(snapshot) = data.store.snapshot(&content) else { break };
                if !send(&mut socket, initial(&snapshot, &[])).await {
                    break;
                }
                started = true;
                theirs = now;
            } else if started && now.partial_cmp(&theirs).is_none_or(|o| o.is_gt()) {
                let since = theirs.clone();
                let update = data.store.read(&content, |doc| doc.export(ExportMode::updates(&since)));
                let Ok(Ok(update)) = update else { break };
                if !send(&mut socket, encode(2, &[&update])).await {
                    break;
                }
                theirs.merge(&now);
            }
        }};
    }

    loop {
        catch_up!();
        tokio::select! {
            message = socket.recv() => {
                let frame = match message {
                    Some(Ok(Message::Binary(frame))) => frame,
                    Some(Ok(Message::Text(text))) => {
                        if text.as_str() == "ping" && socket.send(Message::Text("pong".into())).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => continue,
                };
                let Some((&last, chunk)) = frame.split_first() else { continue };
                partial.extend_from_slice(chunk);
                if partial.len() > MAX_MESSAGE {
                    break;
                }
                if last == 0 {
                    continue;
                }
                let whole = std::mem::take(&mut partial);
                let reply = match decode(&whole) {
                    Some(FromPeer::Update { updates, id: ack }) => {
                        let mut kept = true;
                        for update in updates {
                            // They have what they sent: do not send it back.
                            if let Ok(meta) = LoroDoc::decode_import_blob_meta(update, false) {
                                theirs.merge(&meta.partial_end_vv);
                            }
                            if let Err(e) = data.store.import(&content, update, Origin::Local) {
                                tracing::warn!("an edit was not saved: {e}");
                                kept = false;
                            }
                        }
                        touch(data, &id);
                        kept.then(|| encode(5, &[ack.as_bytes()]))
                    }
                    Some(FromPeer::Awareness(awareness)) => {
                        let _ = room.send((me, Arc::new(awareness.to_vec())));
                        None
                    }
                    Some(FromPeer::RequestSince(vv)) => {
                        let since = VersionVector::decode(vv).unwrap_or_default();
                        data.store
                            .read(&content, |doc| doc.export(ExportMode::updates(&since)))
                            .ok()
                            .and_then(Result::ok)
                            .map(|update| encode(6, &[&update, vv]))
                    }
                    Some(FromPeer::RequestSnapshot) => {
                        data.store.snapshot(&content).ok().map(|s| encode(4, &[&s]))
                    }
                    _ => None,
                };
                if let Some(reply) = reply
                    && !send(&mut socket, reply).await
                {
                    break;
                }
            }
            change = changes.recv() => {
                match change {
                    Ok(change) if change.doc != content => {
                        // Nothing of ours; skip the work below.
                        continue;
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            other = others.recv() => {
                if let Ok((from, awareness)) = other
                    && from != me
                    && !send(&mut socket, encode(3, &[&awareness])).await
                {
                    break;
                }
            }
        }
    }
}

async fn connect(State(server): State<Shared>, Path(id): Path<String>, ws: WebSocketUpgrade) -> Response {
    let Some(content) = session(&server.data, &id) else {
        return Fail::not_found().into_response();
    };
    ws.max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| serve(server, id, content, socket))
}

/// The page's first content for a document it just made.
async fn initialize(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Response {
    let data = &server.data;
    let mut reader = Reader(&bytes);
    let (Some(content), Some(snapshot)) = (session(data, &id), reader.bytes()) else {
        return Fail::not_found().into_response();
    };
    if version(data, &content).is_empty()
        && let Err(e) = data.store.import(&content, snapshot, Origin::Local)
    {
        return Fail(StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    StatusCode::OK.into_response()
}

async fn exists(State(server): State<Shared>, Path(id): Path<String>) -> StatusCode {
    if version(&server.data, &content_id(&id)).is_empty() {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::OK
    }
}

async fn snapshot(State(server): State<Shared>, Path(id): Path<String>) -> Response {
    let content = content_id(&id);
    if server.data.item(&id).is_none() || version(&server.data, &content).is_empty() {
        return Fail::not_found().into_response();
    }
    match server.data.store.snapshot(&content) {
        Ok(bytes) => ([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response(),
        Err(_) => Fail::not_found().into_response(),
    }
}

async fn raw(State(server): State<Shared>, Path(id): Path<String>) -> Result<axum::Json<Value>, Fail> {
    server.data.item(&id).ok_or_else(Fail::not_found)?;
    Ok(axum::Json(server.data.store.json(&content_id(&id))?))
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/sync/document/{id}/connect", get(connect))
        .route("/sync/document/{id}/initialize", post(initialize))
        .route("/sync/document/{id}/exists", get(exists))
        .route("/sync/document/{id}/snapshot", get(snapshot).post(snapshot))
        .route("/sync/document/{id}/raw", get(raw))
        .route("/sync/document/{id}/wakeup", get(|| async { axum::Json(json!({})) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaks_the_editors_wire_format() {
        // PeerUpdate { updates: [[1, 2]], id: "a" } as the page encodes it.
        let mut message = vec![15, 0, 0, 0, 1, 1, 0, 0, 0, 2, 0, 0, 0, 1, 2, 1, 0, 0, 0, b'a'];
        message[0] = (message.len() - 5) as u8;
        match decode(&message) {
            Some(FromPeer::Update { updates, id }) => {
                assert_eq!(updates, vec![&[1u8, 2][..]]);
                assert_eq!(id, "a");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(encode(5, &[b"a"]), vec![5, 0, 0, 0, 5, 1, 0, 0, 0, b'a']);
    }
}
