//! Octropy Cowork: a local server and one window on it.
//!
//! `cowork` opens the app. `cowork --headless` runs it without a window and prints the address
//! that signs a browser in (for tests). `cowork mcp` speaks MCP over stdin and stdout for agents.
//!
//! `COWORK_DATA` moves the data folder, `COWORK_WEB` the web build, `COWORK_PORT` the port,
//! `COWORK_NO_LINK=1` runs without the network program, `COWORK_BEHIND=1` opens the window without
//! taking the focus (for tests).

mod mcp;
mod web;
#[cfg(target_os = "macos")]
mod window;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cowork_core::{Ctx, Link, MemoryHub, Store};

const PORT: u16 = 47811;

fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("COWORK_DATA") {
        return Ok(dir.into());
    }
    let home = std::env::var_os("HOME").context("no home folder")?;
    Ok(PathBuf::from(home).join("Library/Application Support/Octropy Cowork"))
}

fn web_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("COWORK_WEB") {
        return dir.into();
    }
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources/web")));
    match bundled {
        Some(dir) if dir.join("index.html").is_file() => dir,
        // Run from the source tree; a release build never carries the builder's folder.
        _ => PathBuf::from(env!("COWORK_DEV_WEB")),
    }
}

/// Reads a secret, making it first when there is none. Only this user can read the file.
fn secret(path: &Path) -> Result<String> {
    if let Ok(text) = fs::read_to_string(path)
        && !text.trim().is_empty()
    {
        return Ok(text.trim().to_owned());
    }
    let value = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    write_private(path, &value)?;
    Ok(value)
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn link(data: &Path) -> Result<Arc<dyn Link>> {
    if std::env::var_os("COWORK_NO_LINK").is_some() {
        // A computer that knows nobody, with an id that stays.
        let id = secret(&data.join("offline-id"))?;
        let name = std::env::var("COWORK_NAME").unwrap_or_else(|_| "Me".into());
        return Ok(MemoryHub::default().node(&id[..32], &name));
    }
    let link: Arc<dyn Link> = cowork_link::BridgeLink::start();
    // The page wants to know who it is; the network program says so in a moment.
    let asked = Instant::now();
    while link.me().is_none() && asked.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(link)
}

fn main() -> Result<()> {
    let data = data_dir()?;
    fs::create_dir_all(&data)?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|a| a == "mcp") {
        return mcp::stdio(&data);
    }
    let headless = arguments.iter().any(|a| a == "--headless") || std::env::var_os("COWORK_HEADLESS").is_some();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("COWORK_LOG")
                .unwrap_or_else(|_| "warn,cowork=info,cowork_server=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let lock = fs::File::create(data.join("lock"))?;
    if lock.try_lock().is_err() {
        eprintln!("Octropy Cowork is already running.");
        return Ok(());
    }

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let entered = runtime.enter();

    let session = secret(&data.join("session"))?;
    let mcp = secret(&data.join("mcp-token"))?;
    let port: u16 = std::env::var("COWORK_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    // The page keeps its settings per address, so the port stays the same when it can.
    let listener = runtime.block_on(async {
        match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => Ok(listener),
            Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await,
        }
    })?;
    let port = listener.local_addr()?.port();
    write_private(&data.join("port"), &port.to_string())?;

    let ctx = Ctx {
        store: Store::open(data.join("store"))?,
        link: link(&data)?,
        data_dir: data.clone(),
    };
    let api = cowork_server::router(ctx.clone())
        .merge(cowork_sync::router(ctx.clone()))
        .merge(cowork_calls::router(ctx.clone()));
    cowork_sync::start(ctx);

    let door = Arc::new(web::Door { port, session: session.clone(), mcp, web: web_dir() });
    let app = web::app(api, door);
    runtime.spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!("the server stopped: {e}");
        }
    });

    let origin = format!("http://127.0.0.1:{port}");
    let start = format!("{origin}/__start?k={session}");
    if headless {
        println!("{start}");
        std::io::stdout().flush()?;
        runtime.block_on(tokio::signal::ctrl_c())?;
        return Ok(());
    }
    drop(entered);
    #[cfg(target_os = "macos")]
    {
        // The event loop takes this thread; the runtime keeps serving on its own.
        let _entered = runtime.enter();
        return window::run(start, origin, data.join("webview"));
    }
    #[allow(unreachable_code)]
    Ok(())
}
