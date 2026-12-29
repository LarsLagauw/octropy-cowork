//! The local backend: the upstream APIs the page talks to, answered from the store on this
//! computer. There are no accounts and no servers; the person at this computer is the user.

mod absent;
mod account;
mod channels;
mod collab;
mod data;
mod databases;
mod documents;
mod gateway;
mod gql;
mod graphql;
mod items;
mod lexdoc;
mod mcp;
mod messaging;
mod notify;
mod projects;
mod properties;
mod search;
mod static_files;
mod tags;
mod views;
mod soup;

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use cowork_core::Ctx;
use serde_json::{Value, json};

use crate::data::Data;

/// What the handlers share.
pub(crate) struct Server {
    pub data: Data,
    pub schema: gql::Schema,
    /// Events for the open page.
    pub events: tokio::sync::broadcast::Sender<String>,
    pub rooms: collab::Rooms,
    /// This person's changes to databases, for undoing them.
    pub history: databases::History,
    /// Held while a database is read and written back.
    pub writes: std::sync::Mutex<()>,
}

pub(crate) type Shared = Arc<Server>;

/// "It worked", in both places upstream's page looks for it.
pub(crate) fn done() -> serde_json::Value {
    serde_json::json!({ "success": true, "error": false, "data": { "success": true } })
}

/// An error answered as JSON.
pub(crate) struct Fail(pub StatusCode, pub String);

impl Fail {
    pub fn not_found() -> Self {
        Fail(StatusCode::NOT_FOUND, "not found".into())
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": true, "message": self.1 }))).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for Fail {
    fn from(e: E) -> Self {
        Fail(StatusCode::BAD_REQUEST, e.into().to_string())
    }
}

pub(crate) type Answer = Result<Json<Value>, Fail>;

pub(crate) fn ok(value: Value) -> Answer {
    Ok(Json(value))
}

pub(crate) fn body(bytes: &Bytes) -> Value {
    serde_json::from_slice(bytes).unwrap_or_default()
}

fn server(ctx: Ctx) -> Shared {
    let data = Data::new(ctx).expect("the store opens");
    let schema = gql::Schema::load().expect("the schema parses");
    let (events, _) = tokio::sync::broadcast::channel(1024);
    Arc::new(Server { data, schema, events, rooms: Default::default(), history: Default::default(), writes: Default::default() })
}

pub fn router(ctx: Ctx) -> Router {
    let server = server(ctx);
    tokio::spawn(messaging::watch(server.clone()));
    tokio::spawn(static_files::watch(server.clone()));
    tokio::spawn(databases::watch(server.clone()));
    Router::new()
        .merge(absent::router())
        .merge(account::router())
        .merge(graphql::router())
        .merge(documents::router())
        .merge(databases::router())
        .merge(collab::router())
        .merge(gateway::router())
        .merge(messaging::router())
        .merge(mcp::router())
        .merge(properties::router())
        .merge(projects::router())
        .merge(search::router())
        .merge(static_files::router())
        .fallback(unknown)
        .with_state(server)
}

/// Upstream calls this app does not answer: logged, so they can be found.
async fn unknown(State(_): State<Shared>, method: Method, uri: Uri) -> Response {
    tracing::warn!("unanswered {method} {uri}");
    Fail::not_found().into_response()
}
