//! The page's two always-open sockets: upstream's connection gateway, which tells it that
//! something changed, and the storage socket, which it only keeps alive.

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::Shared;

/// An event for the open page: upstream's `{type, data}`, with the data as JSON text.
pub fn event(server: &Shared, kind: &str, data: Value) {
    let _ = server.events.send(json!({ "type": kind, "data": data.to_string() }).to_string());
}

async fn serve(server: Shared, mut socket: WebSocket) {
    let mut events = server.events.subscribe();
    loop {
        tokio::select! {
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    let heartbeat = text.as_str() == "ping" || text.contains("wsping");
                    if heartbeat && socket.send(Message::Text("pong".into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
            event = events.recv() => match event {
                Ok(text) => {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
}

async fn connect(State(server): State<Shared>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| serve(server, socket))
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/connection-gateway", get(connect))
        .route("/websocket", get(connect))
}
