//! The files the page puts inside things: pictures in documents and canvases, what a message
//! attaches, profile and channel pictures. Each is a file document marked `static`, which no list
//! shows. Whoever can read what refers to it has to get it, so when something shared mentions a
//! private one, that file moves to the same space.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::data::{Data, PERSONAL, new_id};
use crate::documents::{file_facts, keep, mime_of, split_name};
use crate::{done, Answer, Fail, Shared, body, items, ok};

const MAX_SIZE: usize = 2 * 1024 * 1024 * 1024;

fn host(headers: &HeaderMap) -> &str {
    headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default()
}

async fn make(State(server): State<Shared>, headers: HeaderMap, bytes: Bytes) -> Answer {
    let request = body(&bytes);
    let (name, file_type) = split_name(request["file_name"].as_str().unwrap_or_default(), "");
    let id = new_id();
    server.data.create(
        &id,
        PERSONAL,
        "file",
        json!({
            "name": name, "fileType": (!file_type.is_empty()).then_some(file_type), "static": true,
            "contentType": request["content_type"], "extension": request["extension_data"],
        }),
    )?;
    let base = format!("http://{}/static-file", host(&headers));
    ok(json!({
        "id": id,
        "upload_url": format!("{base}/upload/{id}"),
        "file_location": format!("{base}/file/{id}"),
    }))
}

async fn upload(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    server.data.item(&id).ok_or_else(Fail::not_found)?;
    keep(&server.data, &id, &bytes)?;
    ok(done())
}

async fn file(State(server): State<Shared>, Path(id): Path<String>) -> Result<Response, Fail> {
    let data = &server.data;
    let item = data.item(&id).ok_or_else(Fail::not_found)?;
    let hash = file_facts(data, &id)["hash"].as_str().map(str::to_owned).ok_or_else(Fail::not_found)?;
    let bytes = data.store.blob(&hash)?.ok_or_else(Fail::not_found)?;
    let kind = item
        .text("contentType")
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| mime_of(item.text("fileType").unwrap_or_default()).to_owned());
    // Somebody else's file must never run as part of the app.
    let policy = "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; sandbox";
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CONTENT_SECURITY_POLICY, policy.to_owned()),
        (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_owned()),
    ];
    Ok((headers, bytes).into_response())
}

async fn metadata(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = data.item(&id).ok_or_else(Fail::not_found)?;
    let uploaded = file_facts(data, &id)["hash"]
        .as_str()
        .is_some_and(|h| data.store.blob_path(h).is_ok_and(|p| p.exists()));
    let file_type = item.text("fileType").unwrap_or_default();
    let name = if file_type.is_empty() {
        item.name().to_owned()
    } else {
        format!("{}.{file_type}", item.name())
    };
    ok(json!({
        "file_id": id, "file_name": name, "is_uploaded": uploaded, "owner_id": item.owner(),
        "s3_key": id, "extension_data": item.meta.get("extension"),
        "content_type": item.text("contentType").unwrap_or_else(|| mime_of(file_type)),
    }))
}

async fn remove(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    server.data.item(&id).ok_or_else(Fail::not_found)?;
    items::delete(&server.data, &id)?;
    ok(done())
}

/// Moves the private files that `doc` refers to into its space.
fn follow(data: &Data, doc: &str, space: &str, private: &mut Vec<String>) {
    if space == PERSONAL || private.is_empty() {
        return;
    }
    let Ok(text) = data.store.json(doc).map(|v: Value| v.to_string()) else { return };
    private.retain(|id| {
        if !text.contains(id.as_str()) {
            return true;
        }
        match items::share(data, id, space) {
            Ok(()) => false,
            Err(e) => {
                tracing::warn!("a file could not follow into {space}: {e}");
                true
            }
        }
    });
}

fn private_files(data: &Data) -> Vec<String> {
    data.all_files()
        .into_iter()
        .filter(|i| i.space == PERSONAL && i.meta.get("static") == Some(&Value::Bool(true)))
        .map(|i| i.id)
        .collect()
}

pub async fn watch(server: Arc<crate::Server>) {
    let mut changes = server.data.store.subscribe();
    loop {
        match changes.recv().await {
            Ok(change) if change.space != PERSONAL && change.kind != "file" => {
                follow(&server.data, &change.doc, &change.space, &mut private_files(&server.data));
            }
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/static-file/api/file", put(make))
        .route("/static-file/api/file/{id}", delete(remove))
        .route("/static-file/api/file/metadata/{id}", get(metadata))
        .route("/static-file/upload/{id}", put(upload))
        .route("/static-file/file/{id}", get(file))
        .layer(DefaultBodyLimit::max(MAX_SIZE))
}
