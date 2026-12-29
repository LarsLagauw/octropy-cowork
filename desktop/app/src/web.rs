//! The page and the lock on the door: the web build served from disk, and the checks that keep
//! every other program and web page on this computer away from the app's APIs.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use serde::Deserialize;

pub struct Door {
    pub port: u16,
    /// Held by this app's window (as a cookie) and by nothing else.
    pub session: String,
    /// Held by the agents the person connects, for `/mcp` only.
    pub mcp: String,
    pub web: PathBuf,
}

impl Door {
    pub fn cookie(&self) -> String {
        format!("cw{}", self.port)
    }

    fn origins(&self) -> [String; 2] {
        [format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)]
    }

    /// Only this machine by its own name (no DNS rebinding), only our own page as origin, and
    /// only somebody holding a secret.
    fn admits(&self, path: &str, headers: &HeaderMap) -> Result<(), StatusCode> {
        let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
        let hosts = self.origins();
        if !text(header::HOST).is_some_and(|h| hosts.iter().any(|x| x == h)) {
            return Err(StatusCode::FORBIDDEN);
        }
        if let Some(origin) = text(header::ORIGIN)
            && !hosts.iter().any(|h| origin == format!("http://{h}"))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if path == "/__start" {
            return Ok(());
        }
        let cookie = self.cookie();
        let has_cookie = headers.get_all(header::COOKIE).iter().any(|value| {
            value.to_str().unwrap_or_default().split(';').any(|part| {
                part.trim()
                    .split_once('=')
                    .is_some_and(|(k, v)| k == cookie && same(v, &self.session))
            })
        });
        let bearer = text(header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer "));
        let has_bearer = bearer.is_some_and(|t| {
            same(t, &self.session) || (path == "/mcp" && same(t, &self.mcp))
        });
        if has_cookie || has_bearer { Ok(()) } else { Err(StatusCode::UNAUTHORIZED) }
    }
}

/// Compares secrets in the same time whatever they hold.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

async fn guard(State(door): State<Arc<Door>>, request: Request, next: Next) -> Response {
    if let Err(status) = door.admits(request.uri().path(), request.headers()) {
        return status.into_response();
    }
    let mut response = next.run(request).await;
    // The page may load and talk to this app only: nothing it does reaches another computer.
    let port = door.port;
    let policy = format!(
        "default-src 'self' data: blob:; \
         script-src 'self' 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' blob:; \
         style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' data: blob:; \
         font-src 'self' data:; worker-src 'self' blob:; frame-src 'self' data: blob:; \
         connect-src 'self' data: blob: ws://127.0.0.1:{port} ws://localhost:{port}; \
         object-src 'none'; base-uri 'self'; form-action 'self'"
    );
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&policy) {
        headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(value);
    }
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

#[derive(Deserialize)]
struct Start {
    k: String,
}

async fn start(State(door): State<Arc<Door>>, Query(start): Query<Start>) -> Response {
    if !same(&start.k, &door.session) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cookie = format!("{}={}; HttpOnly; SameSite=Strict; Path=/", door.cookie(), door.session);
    ([(header::SET_COOKIE, cookie)], Redirect::to("/app/")).into_response()
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A file of the web build; any other path under `/app` is a page of the app.
async fn file(State(door): State<Arc<Door>>, method: Method, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = uri.path();
    let relative = path.strip_prefix("/app").unwrap_or(path).trim_start_matches('/');
    let wanted = Path::new(relative);
    let safe = wanted.components().all(|c| matches!(c, Component::Normal(_)));
    let mut target = door.web.join(wanted);
    let found = safe && !relative.is_empty() && target.is_file();
    if !found {
        // Only pages fall back to the app; a missing script or picture is missing.
        if !path.starts_with("/app") || wanted.extension().is_some() {
            return StatusCode::NOT_FOUND.into_response();
        }
        target = door.web.join("index.html");
    }
    match tokio::fs::read(&target).await {
        Ok(bytes) => {
            // Names under assets carry a hash of their content.
            let cache = if relative.starts_with("assets/") {
                "max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            ([(header::CONTENT_TYPE, mime(&target)), (header::CACHE_CONTROL, cache)], bytes)
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "the web build is missing").into_response(),
    }
}

/// What the settings page shows for connecting an agent. Only the page itself gets past the door
/// to here.
async fn agents(State(door): State<Arc<Door>>) -> Response {
    let command = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "cowork".into());
    axum::Json(serde_json::json!({
        "command": command,
        "url": format!("http://127.0.0.1:{}/mcp", door.port),
        "token": door.mcp,
    }))
    .into_response()
}

/// The APIs, plus the page, behind the door.
pub fn app(api: Router, door: Arc<Door>) -> Router {
    let pages = Router::new()
        .route("/__start", get(start))
        .route("/cowork/agents", get(agents))
        .route("/", get(|| async { Redirect::to("/app/") }))
        .route("/app", get(|| async { Redirect::to("/app/") }))
        .route("/app/", axum::routing::any(file))
        .route("/app/{*path}", axum::routing::any(file))
        .route("/{file}", get(self::file))
        .with_state(door.clone());
    api.merge(pages).layer(middleware::from_fn_with_state(door, guard))
}
