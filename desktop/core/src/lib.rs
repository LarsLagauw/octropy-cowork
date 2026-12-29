//! The shared contract of the app: the local [`Store`], the [`Link`] to other people and the
//! [`Ctx`] every part of the app is handed.
//!
//! One general rule: everything shared is a Loro document in a space. A space is itself a document
//! (its id is the space id) holding its name, kind and members, so membership replicates the same
//! way everything else does.

pub mod link;
pub mod store;

use std::path::PathBuf;
use std::sync::Arc;

pub use link::{Friend, FriendState, Link, LinkEvent, Me, MemoryHub};
pub use store::{Change, DocMeta, Origin, SpaceInfo, SpaceKind, Store};

/// What every part of the app gets: the data on this computer, the way to other people, and where
/// the app keeps its files.
#[derive(Clone)]
pub struct Ctx {
    pub store: Arc<Store>,
    pub link: Arc<dyn Link>,
    pub data_dir: PathBuf,
}

/// How the page names a person: upstream's user ids have the form `cowork|address`. Every part that
/// hands a person to the page uses this, and [`peer_of`] to come back.
pub fn user_id(peer: &str) -> String {
    format!("cowork|{peer}@cowork.local")
}

/// The peer id behind a user id of the page (anything else is returned as it is).
pub fn peer_of(user: &str) -> &str {
    user.strip_prefix("cowork|")
        .and_then(|u| u.strip_suffix("@cowork.local"))
        .unwrap_or(user)
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
