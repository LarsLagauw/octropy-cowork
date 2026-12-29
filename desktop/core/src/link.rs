//! The way to other people: friends, reliable messages and datagrams. The app never talks to the
//! network itself: a separate program does (see `cowork-link`), and tests use [`MemoryHub`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use bytes::Bytes;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// This computer's identity, once the link is up.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    /// The id other people know you by: your account's, the same on every computer linked to it.
    pub id: String,
    pub name: String,
    /// The friend code to hand to somebody who should be able to add you.
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum FriendState {
    Friend,
    /// They asked; answer with [`Link::respond`] using this id.
    #[serde(rename_all = "camelCase")]
    Incoming { request_id: String, note: String },
    /// We asked and they have not answered.
    Outgoing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Friend {
    pub id: String,
    pub name: String,
    pub online: bool,
    #[serde(flatten)]
    pub state: FriendState,
}

#[derive(Debug, Clone)]
pub enum LinkEvent {
    /// [`Link::me`] now answers, or answers something new.
    Me(Me),
    /// [`Link::friends`] changed (a friend, a request, or who is online).
    Friends,
    /// A reliable message, in order per sender and topic.
    Message { peer: String, topic: String, data: Bytes },
    /// An unreliable packet (calls).
    Datagram { peer: String, data: Bytes },
}

pub trait Link: Send + Sync + 'static {
    fn me(&self) -> Option<Me>;
    fn friends(&self) -> Vec<Friend>;
    fn events(&self) -> broadcast::Receiver<LinkEvent>;
    /// Delivers `data` to a friend who is online. Fails when they are not: the sender catches up
    /// later (sync does this on every reconnect). Up to 8 MiB.
    fn send(&self, peer: &str, topic: &str, data: Vec<u8>) -> BoxFuture<'static, Result<()>>;
    /// Unreliable, at most 1200 bytes.
    fn send_datagram(&self, peer: &str, data: &[u8]) -> Result<()>;
    fn add_friend(&self, code: &str, note: &str) -> BoxFuture<'static, Result<()>>;
    fn respond(&self, request_id: &str, accept: bool) -> BoxFuture<'static, Result<()>>;
    fn remove_friend(&self, id: &str) -> BoxFuture<'static, Result<()>>;
    /// Name and picture, told to friends. `avatar` is a small PNG or JPEG.
    fn set_profile(&self, name: &str, avatar: Option<Vec<u8>>) -> BoxFuture<'static, Result<()>>;
    /// A friend's picture, if they have one.
    fn avatar(&self, id: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>>>;
}

/// An in-process network of fake computers, for tests.
#[derive(Default, Clone)]
pub struct MemoryHub {
    nodes: Arc<Mutex<HashMap<String, MemoryNode>>>,
}

struct MemoryNode {
    name: String,
    tx: broadcast::Sender<LinkEvent>,
    friends: Vec<String>,
    requests: Vec<(String, String)>,
    avatar: Option<Vec<u8>>,
}

pub struct MemoryLink {
    id: String,
    hub: MemoryHub,
}

impl MemoryHub {
    /// A new computer on the hub. Its friend code is its id.
    pub fn node(&self, id: &str, name: &str) -> Arc<MemoryLink> {
        let (tx, _) = broadcast::channel(4096);
        self.nodes.lock().unwrap().insert(
            id.to_owned(),
            MemoryNode { name: name.to_owned(), tx, friends: vec![], requests: vec![], avatar: None },
        );
        Arc::new(MemoryLink { id: id.to_owned(), hub: self.clone() })
    }

    fn emit(&self, id: &str, event: LinkEvent) {
        if let Some(node) = self.nodes.lock().unwrap().get(id) {
            let _ = node.tx.send(event);
        }
    }
}

impl MemoryLink {
    fn deliver(&self, peer: &str, event: LinkEvent) -> Result<()> {
        let nodes = self.hub.nodes.lock().unwrap();
        let me = nodes.get(&self.id).ok_or_else(|| anyhow!("gone"))?;
        if !me.friends.iter().any(|f| f == peer) {
            return Err(anyhow!("not a friend"));
        }
        let other = nodes.get(peer).ok_or_else(|| anyhow!("offline"))?;
        let _ = other.tx.send(event);
        Ok(())
    }
}

fn done(result: Result<()>) -> BoxFuture<'static, Result<()>> {
    Box::pin(async move { result })
}

impl Link for MemoryLink {
    fn me(&self) -> Option<Me> {
        let nodes = self.hub.nodes.lock().unwrap();
        let node = nodes.get(&self.id)?;
        Some(Me { id: self.id.clone(), name: node.name.clone(), code: self.id.clone() })
    }

    fn friends(&self) -> Vec<Friend> {
        let nodes = self.hub.nodes.lock().unwrap();
        let Some(me) = nodes.get(&self.id) else { return vec![] };
        let name = |id: &str| nodes.get(id).map(|n| n.name.clone()).unwrap_or_default();
        let friends = me.friends.iter().map(|id| Friend {
            id: id.clone(),
            name: name(id),
            online: nodes.contains_key(id),
            state: FriendState::Friend,
        });
        let requests = me.requests.iter().map(|(id, note)| Friend {
            id: id.clone(),
            name: name(id),
            online: true,
            state: FriendState::Incoming { request_id: id.clone(), note: note.clone() },
        });
        friends.chain(requests).collect()
    }

    fn events(&self) -> broadcast::Receiver<LinkEvent> {
        self.hub.nodes.lock().unwrap()[&self.id].tx.subscribe()
    }

    fn send(&self, peer: &str, topic: &str, data: Vec<u8>) -> BoxFuture<'static, Result<()>> {
        let event = LinkEvent::Message {
            peer: self.id.clone(),
            topic: topic.to_owned(),
            data: data.into(),
        };
        done(self.deliver(peer, event))
    }

    fn send_datagram(&self, peer: &str, data: &[u8]) -> Result<()> {
        let data = Bytes::copy_from_slice(data);
        self.deliver(peer, LinkEvent::Datagram { peer: self.id.clone(), data })
    }

    fn add_friend(&self, code: &str, note: &str) -> BoxFuture<'static, Result<()>> {
        let found = {
            let mut nodes = self.hub.nodes.lock().unwrap();
            nodes.get_mut(code).map(|n| n.requests.push((self.id.clone(), note.to_owned())))
        };
        self.hub.emit(code, LinkEvent::Friends);
        done(found.ok_or_else(|| anyhow!("no such code")))
    }

    fn respond(&self, request_id: &str, accept: bool) -> BoxFuture<'static, Result<()>> {
        {
            let mut nodes = self.hub.nodes.lock().unwrap();
            if let Some(me) = nodes.get_mut(&self.id) {
                me.requests.retain(|(id, _)| id != request_id);
                if accept && !me.friends.iter().any(|f| f == request_id) {
                    me.friends.push(request_id.to_owned());
                }
            }
            if accept
                && let Some(other) = nodes.get_mut(request_id)
                && !other.friends.contains(&self.id)
            {
                other.requests.retain(|(id, _)| id != &self.id);
                other.friends.push(self.id.clone());
            }
        }
        self.hub.emit(&self.id, LinkEvent::Friends);
        self.hub.emit(request_id, LinkEvent::Friends);
        done(Ok(()))
    }

    fn remove_friend(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        if let Some(me) = self.hub.nodes.lock().unwrap().get_mut(&self.id) {
            me.friends.retain(|f| f != id);
        }
        self.hub.emit(&self.id, LinkEvent::Friends);
        done(Ok(()))
    }

    fn set_profile(&self, name: &str, avatar: Option<Vec<u8>>) -> BoxFuture<'static, Result<()>> {
        if let Some(me) = self.hub.nodes.lock().unwrap().get_mut(&self.id) {
            me.name = name.to_owned();
            me.avatar = avatar;
        }
        if let Some(me) = self.me() {
            self.hub.emit(&self.id, LinkEvent::Me(me));
        }
        done(Ok(()))
    }

    fn avatar(&self, id: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>>> {
        let avatar = self.hub.nodes.lock().unwrap().get(id).and_then(|n| n.avatar.clone());
        Box::pin(async move { Ok(avatar) })
    }
}
