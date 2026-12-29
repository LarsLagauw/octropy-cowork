//! Calls between friends with no server: who is in which call, the signalling between the
//! webviews' WebRTC connections, and a local UDP proxy ([`media`]) that carries their media over
//! the [`cowork_core::Link`].
//!
//! The webview does the media itself (WebRTC: Opus, H.264, echo cancellation, noise
//! suppression, congestion control, loss recovery), one peer connection to each other person.
//! A call belongs to a channel. Everybody in it tells the channel's members so every few
//! seconds, and there is nothing else to agree on: whoever says so is in it, a call with nobody
//! left in it is over.
//!
//! Routes, all under `/cowork/calls`: `ws` (events and signalling for the page) and the
//! upstream call API under `call/…`, answered from this computer's own view.

mod media;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use cowork_core::{Ctx, FriendState, LinkEvent, Me, now_ms, peer_of, user_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;

const TOPIC: &str = "calls";
/// How often a member of a call says it is still there.
const HEARTBEAT: Duration = Duration::from_secs(3);
/// Silent this long, a member has gone.
const PEER_TIMEOUT: Duration = Duration::from_secs(10);
/// A call younger than this rings; an older one is only shown.
const RING_FOR: Duration = Duration::from_secs(30);
/// How long the page may be away (a reload) before this computer leaves the call for it.
const UI_GRACE: Duration = Duration::from_secs(15);

/// What computers tell each other about calls.
#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Wire {
    /// I am in the call of this channel, which started `age_ms` ago.
    Here {
        space: String,
        channel: String,
        age_ms: u64,
    },
    Left {
        channel: String,
    },
    Decline {
        channel: String,
    },
    /// From my page to yours: SDP, what is switched on, reactions.
    Signal {
        channel: String,
        data: Value,
    },
}

struct Call {
    /// This computer's id for it. Two people who start at once each have their own, which does
    /// not matter: the channel is what they share.
    id: String,
    space: String,
    by: String,
    started: Instant,
    created: u64,
    /// The others in it, and when each last said so.
    peers: BTreeMap<String, Instant>,
    /// Everybody who was ever in it (this computer too): joined, left.
    seen: BTreeMap<String, (u64, Option<u64>)>,
    declined: bool,
}

impl Call {
    fn arrived(&mut self, peer: &str) {
        self.seen
            .entry(peer.to_owned())
            .or_insert((now_ms(), None))
            .1 = None;
    }

    fn left(&mut self, peer: &str) {
        if let Some(seen) = self.seen.get_mut(peer) {
            seen.1.get_or_insert(now_ms());
        }
    }
}

/// The one call this computer is in.
struct Mine {
    channel: String,
    /// The page's socket holding the call, or since when there has been none.
    page: Result<u64, Instant>,
}

#[derive(Default)]
struct Inner {
    calls: BTreeMap<String, Call>,
    mine: Option<Mine>,
    /// One per other member of my call.
    proxies: HashMap<String, media::Proxy>,
}

struct Calls {
    ctx: Ctx,
    inner: Mutex<Inner>,
    /// Frames for the page.
    page: broadcast::Sender<String>,
    /// One queue to the network, so what is said arrives in the order said.
    outbox: mpsc::UnboundedSender<(String, Vec<u8>)>,
}

/// Starts listening to the link.
fn start(ctx: Ctx) -> Arc<Calls> {
    let (outbox, mut queued) = mpsc::unbounded_channel::<(String, Vec<u8>)>();
    let calls = Arc::new(Calls {
        ctx: ctx.clone(),
        inner: Mutex::default(),
        page: broadcast::channel(256).0,
        outbox,
    });
    let link = ctx.link.clone();
    tokio::spawn(async move {
        while let Some((peer, data)) = queued.recv().await {
            // Failing means they are offline, which the heartbeat covers.
            let _ = tokio::time::timeout(HEARTBEAT, link.send(&peer, TOPIC, data)).await;
        }
    });
    tokio::spawn(listen(calls.clone(), ctx.link.events()));
    calls
}

/// The calls routes. Must be called inside a tokio runtime: it starts the task that listens to
/// the link.
pub fn router(ctx: Ctx) -> Router {
    Router::new()
        .route("/cowork/calls/ws", get(socket))
        .route("/cowork/calls/call/active", get(all_active))
        .route(
            "/cowork/calls/call/settings",
            get(recording_settings).put(recording_settings),
        )
        .route("/cowork/calls/call/meetings", get(no_meetings))
        .route("/cowork/calls/call/meetings/active", get(no_meetings))
        .route(
            "/cowork/calls/call/{channel}",
            get(start_or_join).delete(leave),
        )
        .route("/cowork/calls/call/{channel}/active", get(active))
        .route("/cowork/calls/call/record/{id}", get(record))
        .route("/cowork/calls/call/record/{id}/join", post(join_by_id))
        .route("/cowork/calls/call/record/{id}/decline", post(decline))
        .with_state(start(ctx))
}

async fn listen(calls: Arc<Calls>, mut events: broadcast::Receiver<LinkEvent>) {
    let mut beat = tokio::time::interval(HEARTBEAT);
    loop {
        tokio::select! {
            _ = beat.tick() => calls.tick(),
            event = events.recv() => match event {
                Ok(LinkEvent::Datagram { peer, data }) => calls.datagram(&peer, &data),
                Ok(LinkEvent::Message { peer, topic, data }) if topic == TOPIC => {
                    if let Ok(wire) = serde_json::from_slice(&data) {
                        calls.heard(&peer, wire);
                    }
                }
                Ok(LinkEvent::Friends) => calls.drop_offline(),
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

impl Calls {
    fn me(&self) -> Option<Me> {
        self.ctx.link.me()
    }

    /// The space a channel belongs to (a space may itself be used as a channel).
    fn space_of(&self, channel: &str) -> Option<String> {
        match self.ctx.store.meta(channel) {
            Some(meta) => Some(meta.space),
            None => self.ctx.store.space(channel).map(|s| s.id),
        }
    }

    fn online(&self) -> Vec<String> {
        let friends = self.ctx.link.friends().into_iter();
        friends
            .filter(|f| f.online && f.state == FriendState::Friend)
            .map(|f| f.id)
            .collect()
    }

    fn name(&self, space: &str, peer: &str) -> String {
        let in_space = self
            .ctx
            .store
            .space(space)
            .and_then(|s| s.members.get(peer).cloned());
        let friend = || {
            self.ctx
                .link
                .friends()
                .into_iter()
                .find(|f| f.id == peer)
                .map(|f| f.name)
        };
        in_space
            .filter(|n| !n.is_empty())
            .or_else(friend)
            .unwrap_or_default()
    }

    fn send(&self, peer: &str, wire: &Wire) {
        if let Ok(data) = serde_json::to_vec(wire) {
            let _ = self.outbox.send((peer.to_owned(), data));
        }
    }

    /// Tells every member of the space who can be reached.
    fn broadcast(&self, space: &str, wire: &Wire) {
        let online = self.online();
        for peer in online.iter().filter(|p| self.ctx.store.is_member(space, p)) {
            self.send(peer, wire);
        }
    }

    fn emit(&self, kind: &str, data: Value) {
        let _ = self
            .page
            .send(json!({ "type": kind, "data": data }).to_string());
    }

    fn emit_call(&self, kind: &str, channel: &str, call: &Call) {
        let by = user_id(&call.by);
        self.emit(
            kind,
            json!({ "channel_id": channel, "call_id": call.id, "created_by": by }),
        );
    }

    /// Who the page should be connected to.
    fn emit_peers(&self, inner: &Inner) {
        let (Some(mine), Some(me)) = (&inner.mine, self.me()) else {
            return;
        };
        let Some(call) = inner.calls.get(&mine.channel) else {
            return;
        };
        let person = |id: &str, name: String| json!({ "id": user_id(id), "name": name });
        let peers: Vec<_> = call
            .peers
            .keys()
            .map(|p| person(p, self.name(&call.space, p)))
            .collect();
        let me = person(&me.id, me.name.clone());
        self.emit(
            "peers",
            json!({ "channel": mine.channel, "me": me, "peers": peers }),
        );
    }

    fn here(&self, channel: &str, call: &Call) {
        let age_ms = call.started.elapsed().as_millis() as u64;
        let wire = Wire::Here {
            space: call.space.clone(),
            channel: channel.to_owned(),
            age_ms,
        };
        self.broadcast(&call.space, &wire);
    }

    fn new_call(&self, space: String, by: String, age: Duration) -> Call {
        Call {
            id: uuid::Uuid::new_v4().to_string(),
            space,
            by,
            started: Instant::now().checked_sub(age).unwrap_or_else(Instant::now),
            created: now_ms().saturating_sub(age.as_millis() as u64),
            peers: BTreeMap::new(),
            seen: BTreeMap::new(),
            declined: false,
        }
    }

    fn join(&self, channel: &str) -> Result<Value, StatusCode> {
        let me = self.me().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        let space = self.space_of(channel).ok_or(StatusCode::NOT_FOUND)?;
        let mut inner = self.inner.lock().unwrap();
        if inner.mine.as_ref().is_some_and(|m| m.channel != channel) {
            self.leave_mine(&mut inner);
        }
        let started = !inner.calls.contains_key(channel);
        let call = inner
            .calls
            .entry(channel.to_owned())
            .or_insert_with(|| self.new_call(space, me.id.clone(), Duration::ZERO));
        call.arrived(&me.id);
        self.here(channel, call);
        self.save(channel, call, None);
        let token = json!({
            "callId": call.id, "channelId": channel, "roomName": call.id,
            // The page's room connects by channel; there is no server to address.
            "serverUrl": "", "token": channel, "participantId": user_id(&me.id), "started": started,
            "consentRequired": false, "recordingEnabled": false, "recordingStopped": false,
            "canStopRecording": false, "canResumeRecording": false, "shareToken": null,
        });
        inner.mine.get_or_insert_with(|| Mine {
            channel: channel.to_owned(),
            page: Err(Instant::now()),
        });
        self.emit_peers(&inner);
        Ok(token)
    }

    /// Leaves the call this computer is in, if any.
    fn leave_mine(&self, inner: &mut Inner) {
        let Some(mine) = inner.mine.take() else {
            return;
        };
        inner.proxies.clear();
        let Some(call) = inner.calls.get_mut(&mine.channel) else {
            return;
        };
        if let Some(me) = self.me() {
            call.left(&me.id);
        }
        self.broadcast(
            &call.space,
            &Wire::Left {
                channel: mine.channel.clone(),
            },
        );
        self.emit_call("call_participant_left", &mine.channel, call);
        self.end_if_empty(inner, &mine.channel);
    }

    fn end_if_empty(&self, inner: &mut Inner, channel: &str) {
        let held = inner.mine.as_ref().is_some_and(|m| m.channel == channel);
        if held || inner.calls.get(channel).is_none_or(|c| !c.peers.is_empty()) {
            return;
        }
        if let Some(call) = inner.calls.remove(channel) {
            self.save(channel, &call, Some(now_ms()));
            self.emit_call("call_ended", channel, &call);
        }
    }

    /// `peer` is no longer in the call of `channel`.
    fn gone(&self, inner: &mut Inner, channel: &str, peer: &str) {
        let Some(call) = inner.calls.get_mut(channel) else {
            return;
        };
        if call.peers.remove(peer).is_none() {
            return;
        }
        call.left(peer);
        self.save(channel, call, None);
        self.emit_call("call_participant_left", channel, call);
        if inner.mine.as_ref().is_some_and(|m| m.channel == channel) {
            inner.proxies.remove(peer);
            self.emit_peers(inner);
        }
        self.end_if_empty(inner, channel);
    }

    fn heard(&self, peer: &str, wire: Wire) {
        let mut inner = self.inner.lock().unwrap();
        let channel = match &wire {
            Wire::Here { channel, .. }
            | Wire::Left { channel }
            | Wire::Decline { channel }
            | Wire::Signal { channel, .. } => channel.clone(),
        };
        // Only a member of the channel's space has any say about its call.
        let space = match &wire {
            Wire::Here { space, .. } => Some(space.clone()),
            _ => inner.calls.get(&channel).map(|c| c.space.clone()),
        };
        let Some(space) = space else { return };
        if !self.ctx.store.is_member(&space, peer)
            || self.space_of(&channel).is_some_and(|s| s != space)
        {
            return;
        }
        match wire {
            Wire::Here { age_ms, .. } => {
                let age = Duration::from_millis(age_ms);
                let new = !inner.calls.contains_key(&channel);
                let call = inner
                    .calls
                    .entry(channel.clone())
                    .or_insert_with(|| self.new_call(space, peer.to_owned(), age));
                let arrived = call.peers.insert(peer.to_owned(), Instant::now()).is_none();
                if !arrived {
                    return;
                }
                call.arrived(peer);
                self.save(&channel, call, None);
                if new && age < RING_FOR {
                    self.emit_call("call_started", &channel, call);
                } else if new {
                    self.emit("calls_changed", json!({}));
                }
                self.emit_call("call_participant_joined", &channel, call);
                if inner.mine.as_ref().is_some_and(|m| m.channel == channel) {
                    self.emit_peers(&inner);
                }
            }
            Wire::Left { .. } => self.gone(&mut inner, &channel, peer),
            Wire::Decline { .. } => {
                let Some(call) = inner.calls.get(&channel) else {
                    return;
                };
                let name = self.name(&call.space, peer);
                self.emit(
                    "call_peer_declined",
                    json!({ "call_id": call.id, "name": name }),
                );
            }
            Wire::Signal { mut data, .. } => {
                if inner.mine.as_ref().is_none_or(|m| m.channel != channel) {
                    return;
                }
                if let Some(sdp) = data["sdp"].as_str() {
                    let Some(addr) = self.proxy(&mut inner, peer) else {
                        return;
                    };
                    data["sdp"] = media::with_candidate(sdp, addr).into();
                }
                let from = user_id(peer);
                self.emit(
                    "signal",
                    json!({ "channel": channel, "from": from, "data": data }),
                );
            }
        }
    }

    /// The local address that stands for `peer`, opened on first use.
    fn proxy(&self, inner: &mut Inner, peer: &str) -> Option<std::net::SocketAddr> {
        if let Some(proxy) = inner.proxies.get(peer) {
            return Some(proxy.addr);
        }
        let proxy = media::Proxy::open(peer.to_owned(), self.ctx.link.clone())
            .inspect_err(|e| tracing::error!("call media socket: {e}"))
            .ok()?;
        let addr = proxy.addr;
        inner.proxies.insert(peer.to_owned(), proxy);
        Some(addr)
    }

    fn datagram(&self, peer: &str, data: &Bytes) {
        if let Some(proxy) = self.inner.lock().unwrap().proxies.get_mut(peer) {
            proxy.deliver(data);
        }
    }

    fn tick(&self) {
        let mut inner = self.inner.lock().unwrap();
        let silent: Vec<(String, String)> = inner
            .calls
            .iter()
            .flat_map(|(channel, call)| {
                let late = call
                    .peers
                    .iter()
                    .filter(|(_, at)| at.elapsed() > PEER_TIMEOUT);
                late.map(|(peer, _)| (channel.clone(), peer.clone()))
            })
            .collect();
        for (channel, peer) in silent {
            self.gone(&mut inner, &channel, &peer);
        }
        let Some(mine) = &inner.mine else { return };
        if mine.page.is_err_and(|since| since.elapsed() > UI_GRACE) {
            self.leave_mine(&mut inner);
        } else if let Some(call) = inner.calls.get(&mine.channel) {
            self.here(&mine.channel, call);
        }
    }

    /// The link says who is online; whoever is not has left.
    fn drop_offline(&self) {
        let online = self.online();
        let mut inner = self.inner.lock().unwrap();
        let offline: Vec<(String, String)> = inner
            .calls
            .iter()
            .flat_map(|(channel, call)| {
                let gone = call.peers.keys().filter(|p| !online.contains(p));
                gone.map(|peer| (channel.clone(), peer.clone()))
            })
            .collect();
        for (channel, peer) in offline {
            self.gone(&mut inner, &channel, &peer);
        }
    }

    // ---- history: one `call` document per call, in the personal space, which is never sent ----

    fn record_json(&self, channel: &str, call: &Call, ended: Option<u64>) -> Value {
        let participants: Vec<_> = call
            .seen
            .iter()
            .map(|(peer, (joined, left))| {
                let left = left.or(ended).map(iso);
                json!({ "userId": user_id(peer), "joinedAt": iso(*joined), "leftAt": left })
            })
            .collect();
        // The channel's own name; the space's is the team's or "Personal".
        let channel_name = self
            .ctx
            .store
            .json(channel)
            .ok()
            .and_then(|v| v["meta"]["name"].as_str().map(str::to_owned))
            .filter(|name| !name.is_empty())
            .or_else(|| self.ctx.store.space(&call.space).map(|s| s.name));
        let mut record = json!({
            "callId": call.id, "channelId": channel, "channelName": channel_name,
            "createdBy": user_id(&call.by), "isActive": ended.is_none(),
            "startedAt": iso(call.created), "endedAt": ended.map(iso),
            "durationMs": ended.map(|e| e.saturating_sub(call.created)),
            "participants": participants, "guests": [], "transcript": [], "recordingParts": [],
            "recordingEnabled": false, "shareWithTeam": false, "userAccessLevel": "owner",
            "viewerHasDeclined": call.declined,
        });
        if ended.is_some() {
            record["discussion"] = json!({ "kind": "call_chat", "call_id": call.id });
        }
        record
    }

    fn save(&self, channel: &str, call: &Call, ended: Option<u64>) {
        let store = &self.ctx.store;
        if store.meta(&call.id).is_none() && store.create(&call.id, "personal", "call").is_err() {
            return;
        }
        let record = self.record_json(channel, call, ended).to_string();
        let saved = store.write(&call.id, |doc| {
            doc.get_map("call").insert("record", record.as_str())?;
            Ok(())
        });
        if let Err(e) = saved {
            tracing::warn!("call history: {e}");
        }
    }

    fn channel_of(inner: &Inner, id: &str) -> Option<String> {
        inner
            .calls
            .iter()
            .find(|(_, c)| c.id == id)
            .map(|(channel, _)| channel.clone())
    }
}

/// `2026-12-29T12:00:00.000Z` from milliseconds since 1970.
fn iso(ms: u64) -> String {
    let (days, ms) = (ms / 86_400_000, ms % 86_400_000);
    // Howard Hinnant's civil-from-days.
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

// ---- the page's socket ----

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum FromPage {
    /// This page holds the call of this channel and wants to know who is in it.
    Ready { channel: String },
    Signal {
        channel: String,
        to: String,
        data: Value,
    },
}

async fn socket(State(calls): State<Arc<Calls>>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| serve(calls, socket))
}

async fn serve(calls: Arc<Calls>, mut socket: WebSocket) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut frames = calls.page.subscribe();
    // What is ringing now, for a page that opened after it began.
    let ringing: Vec<String> = {
        let inner = calls.inner.lock().unwrap();
        let mine = inner.mine.as_ref().map(|m| m.channel.as_str());
        inner
            .calls
            .iter()
            .filter(|(channel, c)| {
                mine != Some(channel.as_str()) && !c.declined && c.started.elapsed() < RING_FOR
            })
            .map(|(channel, c)| {
                let data = json!({ "channel_id": channel, "call_id": c.id,
                    "created_by": user_id(&c.by) });
                json!({ "type": "call_started", "data": data }).to_string()
            })
            .collect()
    };
    for frame in ringing {
        if socket.send(Message::Text(frame.into())).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            frame = frames.recv() => match frame {
                Ok(frame) => if socket.send(Message::Text(frame.into())).await.is_err() {
                    break;
                },
                Err(broadcast::error::RecvError::Lagged(_)) => break,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    if let Ok(said) = serde_json::from_str(&text) {
                        calls.page_said(number, said);
                    }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
    let mut inner = calls.inner.lock().unwrap();
    if let Some(mine) = inner.mine.as_mut().filter(|m| m.page == Ok(number)) {
        mine.page = Err(Instant::now());
    }
}

impl Calls {
    fn page_said(&self, number: u64, said: FromPage) {
        let mut inner = self.inner.lock().unwrap();
        match said {
            FromPage::Ready { channel } => {
                let Some(mine) = inner.mine.as_mut().filter(|m| m.channel == channel) else {
                    // It slept or was away too long: the page has to join again.
                    self.emit("not_in_call", json!({ "channel": channel }));
                    return;
                };
                mine.page = Ok(number);
                self.emit_peers(&inner);
            }
            FromPage::Signal {
                channel,
                to,
                mut data,
            } => {
                let to = peer_of(&to).to_owned();
                let Some(call) = inner.calls.get(&channel) else {
                    return;
                };
                let held = inner.mine.as_ref().is_some_and(|m| m.channel == channel);
                if !held || !call.peers.contains_key(&to) {
                    return;
                }
                if let Some(sdp) = data["sdp"].as_str() {
                    data["sdp"] = media::strip_candidates(sdp).into();
                }
                self.send(&to, &Wire::Signal { channel, data });
            }
        }
    }
}

// ---- the call API the page knows ----

async fn start_or_join(State(calls): State<Arc<Calls>>, Path(channel): Path<String>) -> Response {
    match calls.join(&channel) {
        Ok(token) => Json(token).into_response(),
        Err(status) => status.into_response(),
    }
}

async fn join_by_id(State(calls): State<Arc<Calls>>, Path(id): Path<String>) -> Response {
    let channel = Calls::channel_of(&calls.inner.lock().unwrap(), &id);
    match channel {
        Some(channel) => start_or_join(State(calls), Path(channel)).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn leave(State(calls): State<Arc<Calls>>, Path(channel): Path<String>) -> Json<Value> {
    let mut inner = calls.inner.lock().unwrap();
    if inner.mine.as_ref().is_some_and(|m| m.channel == channel) {
        calls.leave_mine(&mut inner);
    }
    Json(json!({ "callEnded": !inner.calls.contains_key(&channel) }))
}

fn summary(channel: &str, call: &Call) -> Value {
    json!({ "callId": call.id, "channelId": channel, "createdAt": iso(call.created),
        "createdBy": user_id(&call.by) })
}

async fn active(State(calls): State<Arc<Calls>>, Path(channel): Path<String>) -> Response {
    match calls.inner.lock().unwrap().calls.get(&channel) {
        Some(call) => Json(summary(&channel, call)).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn all_active(State(calls): State<Arc<Calls>>) -> Json<Value> {
    let inner = calls.inner.lock().unwrap();
    let mut listed: Vec<_> = inner.calls.iter().collect();
    listed.sort_by_key(|(_, c)| std::cmp::Reverse(c.created));
    let listed: Vec<_> = listed
        .into_iter()
        .map(|(channel, call)| {
            let held = inner.mine.as_ref().is_some_and(|m| &m.channel == channel);
            let mut item = summary(channel, call);
            item["participantCount"] = (call.peers.len() + usize::from(held)).into();
            item
        })
        .collect();
    Json(json!({ "calls": listed }))
}

async fn record(State(calls): State<Arc<Calls>>, Path(id): Path<String>) -> Response {
    let inner = calls.inner.lock().unwrap();
    if let Some((channel, call)) = inner.calls.iter().find(|(_, c)| c.id == id) {
        return Json(calls.record_json(channel, call, None)).into_response();
    }
    drop(inner);
    let store = &calls.ctx.store;
    let saved = store
        .meta(&id)
        .filter(|m| m.kind == "call" && m.deleted.is_none());
    let record = saved.and_then(|_| {
        let doc = store.json(&id).ok()?;
        serde_json::from_str::<Value>(doc["call"]["record"].as_str()?).ok()
    });
    let Some(mut record) = record else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Written while the app was running and never finished: it is over.
    record["isActive"] = false.into();
    Json(record).into_response()
}

/// Turns a ringing call down: the others are told, this computer stops ringing.
async fn decline(State(calls): State<Arc<Calls>>, Path(id): Path<String>) -> Response {
    let mut inner = calls.inner.lock().unwrap();
    let Some(channel) = Calls::channel_of(&inner, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let me = calls.me().map(|m| m.id).unwrap_or_default();
    if let Some(call) = inner.calls.get_mut(&channel) {
        call.declined = true;
        for peer in call.peers.keys() {
            calls.send(
                peer,
                &Wire::Decline {
                    channel: channel.clone(),
                },
            );
        }
        let data = json!({ "channel_id": channel, "call_id": call.id, "user_id": user_id(&me) });
        calls.emit("call_declined", data);
    }
    Json(json!({})).into_response()
}

/// Nothing is recorded: there is no server to record on.
async fn recording_settings() -> Json<Value> {
    Json(json!({ "recordingEnabled": false, "requireConsent": false }))
}

/// Scheduled and link meetings need a server; there are none.
async fn no_meetings() -> Json<Value> {
    Json(json!({ "meetings": [] }))
}

#[cfg(test)]
mod tests {
    use cowork_core::{Link, MemoryHub, SpaceKind, Store};

    use super::*;

    #[test]
    fn dates() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_709_210_096_007), "2024-02-29T12:34:56.007Z");
    }

    /// The others in this computer's `chat` call, or none if it has no such call.
    fn others(calls: &Calls) -> Option<Vec<String>> {
        let inner = calls.inner.lock().unwrap();
        let call = inner.calls.get("chat")?;
        Some(call.peers.keys().cloned().collect())
    }

    #[tokio::test(start_paused = true)]
    async fn who_goes_silent_is_dropped_from_the_call() {
        let hub = MemoryHub::default();
        let [a, b] = ["alice", "bob"].map(|id| hub.node(id, id));
        a.add_friend("bob", "").await.unwrap();
        b.respond("alice", true).await.unwrap();
        let members = ["alice", "bob"].map(|id| (id.to_owned(), id.to_owned()));
        let folder = std::env::temp_dir().join(format!("cw-calls-{}", uuid::Uuid::new_v4()));
        let [alice, bob] = [a.clone(), b].map(|link| {
            let data_dir = folder.join(link.me().unwrap().id);
            let store = Store::open(&data_dir).unwrap();
            store
                .create_space("dm", "", SpaceKind::Direct, &members)
                .unwrap();
            store.create("chat", "dm", "channel").unwrap();
            start(Ctx {
                store,
                link,
                data_dir,
            })
        });
        let delivered = || tokio::time::sleep(Duration::from_millis(100));
        alice.join("chat").unwrap();
        delivered().await;
        bob.join("chat").unwrap();
        delivered().await;
        assert_eq!(others(&alice).unwrap(), ["bob"]);
        assert_eq!(others(&bob).unwrap(), ["alice"]);

        // No longer a friend: gone for Alice at once, and for Bob when her heartbeat stops.
        a.remove_friend("bob").await.unwrap();
        delivered().await;
        assert!(others(&alice).unwrap().is_empty());
        assert_eq!(others(&bob).unwrap(), ["alice"]);
        tokio::time::sleep(PEER_TIMEOUT + HEARTBEAT).await;
        assert!(others(&bob).unwrap().is_empty());

        // Neither has a page here, so after the grace both leave and the call is over.
        tokio::time::sleep(UI_GRACE).await;
        assert_eq!(others(&alice), None);
        assert_eq!(others(&bob), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
