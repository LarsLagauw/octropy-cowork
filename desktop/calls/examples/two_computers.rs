//! For testing calls without an app or a network: three pretend computers on a `MemoryHub`,
//! each with its own data and its own port on this one, serving a folder of test pages.
//!
//! `cargo run -p cowork-calls --example two_computers -- <pages folder> <data folder>`
//!
//! Alice, Bob and Carol are friends, on ports 47801 to 47803. `dm-alice-bob-chat` is the
//! conversation of the first two, `team-chat` the channel all three are in.

use std::path::PathBuf;

use axum::extract::Path;
use axum::http::header::CONTENT_TYPE;
use axum::routing::get;
use cowork_core::{Ctx, Link, MemoryHub, SpaceKind, Store};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let pages = PathBuf::from(args.next().expect("pages folder"));
    let data = PathBuf::from(args.next().expect("data folder"));
    let hub = MemoryHub::default();
    let names = [("alice", "Alice"), ("bob", "Bob"), ("carol", "Carol")];
    let links: Vec<_> = names.iter().map(|(id, name)| hub.node(id, name)).collect();
    for (i, link) in links.iter().enumerate() {
        for other in &links[i + 1..] {
            let (mine, theirs) = (link.me().unwrap(), other.me().unwrap());
            link.add_friend(&theirs.code, "").await?;
            other.respond(&mine.id, true).await?;
        }
    }
    let spaces: [(&str, &str, SpaceKind, &[usize]); 2] = [
        (
            "dm-alice-bob",
            "dm-alice-bob-chat",
            SpaceKind::Direct,
            &[0, 1],
        ),
        ("team", "team-chat", SpaceKind::Team, &[0, 1, 2]),
    ];
    for (i, link) in links.into_iter().enumerate() {
        let data_dir = data.join(names[i].0);
        let store = Store::open(&data_dir)?;
        for (space, channel, kind, members) in spaces {
            if !members.contains(&i) || store.meta(space).is_some() {
                continue;
            }
            let members: Vec<_> = members
                .iter()
                .map(|&m| (names[m].0.into(), names[m].1.into()))
                .collect();
            store.create_space(space, "Test", kind, &members)?;
            store.create(channel, space, "channel")?;
        }
        let ctx = Ctx {
            store,
            link,
            data_dir,
        };
        let pages = pages.clone();
        let file = get(move |Path(name): Path<String>| {
            let path = pages.join(name.replace("..", ""));
            async move {
                let kind = match path.extension().and_then(|e| e.to_str()) {
                    Some("js") => "text/javascript",
                    Some("html") => "text/html",
                    _ => "application/octet-stream",
                };
                (
                    [(CONTENT_TYPE, kind)],
                    tokio::fs::read(path).await.unwrap_or_default(),
                )
            }
        });
        let app = cowork_calls::router(ctx).route("/test/{name}", file);
        let port = 47801 + i as u16;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
        println!("{} on http://127.0.0.1:{port}", names[i].1);
        tokio::spawn(async move { axum::serve(listener, app).await });
    }
    tokio::signal::ctrl_c().await?;
    Ok(())
}
