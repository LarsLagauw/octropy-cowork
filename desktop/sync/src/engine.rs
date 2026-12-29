//! Keeps the spaces two people have in common the same on both computers.
//!
//! When a friend's app connects, each side sends a summary: every document of the shared spaces and
//! the version it has. Each then sends what the other lacks, and from then on every change as it
//! happens. What the other holds is remembered, so nothing is echoed back. Membership is checked on
//! the way out and on the way in.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use cowork_core::store::SPACE_KIND;
use cowork_core::{Ctx, DocMeta, FriendState, Link, LinkEvent, Origin, SpaceKind};
use loro::{LoroDoc, VersionVector};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::mpsc;

use crate::blobs::{self, Blobs, Took};
use crate::spaces::{self, PERSONAL};
use crate::wire::{self, BATCH, Item, Msg, TOPIC};

/// What a link sends itself when a connection is up again (`cowork_link::LINK_UP`).
const LINK_UP: &str = "link/up";
/// Changes this close together leave as one message.
const DEBOUNCE: Duration = Duration::from_millis(40);
const TICK: Duration = Duration::from_secs(5);
const SUMMARY_ITEMS: usize = 500;
/// The most one message may grow to out of its parts.
const MAX_JOINED: usize = 512 * 1024 * 1024;

/// What a friend's computer is known to have of a document.
struct Held {
    space: String,
    vv: VersionVector,
    deleted: bool,
}

struct Peer {
    /// Tells a failed send of an earlier connection from one of this one.
    generation: u64,
    /// Messages leave from here one at a time, in order.
    out: mpsc::UnboundedSender<Vec<u8>>,
    /// Their summary has arrived: from here on changes are pushed.
    synced: bool,
    held: HashMap<String, Held>,
    parts: Vec<u8>,
    summary: Vec<(DocMeta, VersionVector)>,
}

struct Engine {
    ctx: Ctx,
    me: String,
    name: String,
    peers: HashMap<String, Peer>,
    /// Who was in each space when last looked, to notice somebody new.
    members: HashMap<String, BTreeSet<String>>,
    blobs: Blobs,
    generation: u64,
    failed: mpsc::UnboundedSender<(String, u64)>,
}

/// Starts replicating, on the current tokio runtime.
pub fn start(ctx: Ctx) {
    let events = ctx.link.events();
    let changes = ctx.store.subscribe();
    tokio::spawn(run(ctx, events, changes));
}

async fn run(
    ctx: Ctx,
    mut events: tokio::sync::broadcast::Receiver<LinkEvent>,
    mut changes: tokio::sync::broadcast::Receiver<cowork_core::Change>,
) {
    let (failed, mut failures) = mpsc::unbounded_channel();
    let mut engine = Engine::new(ctx, failed);
    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(LinkEvent::Me(_) | LinkEvent::Friends) => engine.friends_changed(),
                Ok(LinkEvent::Message { peer, topic, data }) => {
                    if let Err(e) = engine.message(&peer, &topic, &data) {
                        tracing::warn!("sync message from {peer}: {e}");
                    }
                }
                Ok(LinkEvent::Datagram { .. }) => {}
                Err(RecvError::Lagged(_)) => engine.start_over(),
                Err(RecvError::Closed) => return,
            },
            change = changes.recv() => {
                let mut docs = BTreeSet::new();
                let mut lagged = false;
                match change {
                    Ok(change) => { docs.insert(change.doc); }
                    Err(RecvError::Lagged(_)) => lagged = true,
                    Err(RecvError::Closed) => return,
                }
                tokio::time::sleep(DEBOUNCE).await;
                loop {
                    match changes.try_recv() {
                        Ok(change) => { docs.insert(change.doc); }
                        Err(TryRecvError::Lagged(_)) => lagged = true,
                        Err(_) => break,
                    }
                }
                engine.changed(docs);
                if lagged {
                    engine.start_over();
                }
            }
            Some((peer, generation)) = failures.recv() => engine.lost(&peer, generation),
            _ = tick.tick() => engine.friends_changed(),
        }
    }
}

impl Engine {
    fn new(ctx: Ctx, failed: mpsc::UnboundedSender<(String, u64)>) -> Self {
        let members = ctx
            .store
            .spaces()
            .into_iter()
            .map(|s| (s.id, s.members.into_keys().collect()))
            .collect();
        let mut blobs = Blobs::new(ctx.data_dir.join("partial"));
        for meta in ctx.store.of_kind("file") {
            blobs.check(&ctx.store, &meta.id);
        }
        Self {
            ctx,
            me: String::new(),
            name: String::new(),
            peers: HashMap::new(),
            members,
            blobs,
            generation: 0,
            failed,
        }
    }

    /// Follows the friend list: a conversation for every friend, and replication with those whose
    /// app is connected.
    fn friends_changed(&mut self) {
        let Some(me) = self.ctx.link.me() else {
            return;
        };
        if me.id != self.me || me.name != self.name {
            self.me = me.id.clone();
            self.name = me.name.clone();
            for space in self.ctx.store.spaces() {
                self.set_own_name(&space.id);
            }
        }
        let mut online = HashSet::new();
        for friend in self.ctx.link.friends() {
            if friend.state != FriendState::Friend {
                continue;
            }
            if let Err(e) = spaces::ensure_direct(
                &self.ctx.store,
                (&me.id, &me.name),
                (&friend.id, &friend.name),
            ) {
                tracing::warn!("no conversation with {}: {e}", friend.id);
            }
            if friend.online {
                online.insert(friend.id);
            }
        }
        let gone: Vec<String> = self
            .peers
            .keys()
            .filter(|p| !online.contains(*p))
            .cloned()
            .collect();
        for peer in gone {
            self.peers.remove(&peer);
            self.blobs.gone(&peer);
        }
        for peer in online {
            if !self.peers.contains_key(&peer) {
                self.up(&peer);
            }
        }
        self.ask_blobs();
    }

    /// Begins anew with a friend: whatever was in flight may be gone.
    fn up(&mut self, peer: &str) {
        self.generation += 1;
        let generation = self.generation;
        let (out, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();
        let link: Arc<dyn Link> = self.ctx.link.clone();
        let failed = self.failed.clone();
        let to = peer.to_owned();
        tokio::spawn(async move {
            while let Some(message) = queue.recv().await {
                if let Err(e) = link.send(&to, TOPIC, message).await {
                    tracing::debug!("could not send to {to}: {e}");
                    let _ = failed.send((to, generation));
                    return;
                }
            }
        });
        self.blobs.gone(peer);
        self.peers.insert(
            peer.to_owned(),
            Peer {
                generation,
                out,
                synced: false,
                held: HashMap::new(),
                parts: Vec::new(),
                summary: Vec::new(),
            },
        );
        self.send_summary(peer, None);
    }

    fn lost(&mut self, peer: &str, generation: u64) {
        if self
            .peers
            .get(peer)
            .is_some_and(|p| p.generation == generation)
        {
            self.peers.remove(peer);
            self.blobs.gone(peer);
        }
    }

    fn start_over(&mut self) {
        self.peers.clear();
        self.friends_changed();
    }

    fn is_friend(&self, peer: &str) -> bool {
        self.ctx
            .link
            .friends()
            .iter()
            .any(|f| f.id == peer && f.state == FriendState::Friend)
    }

    fn shared(&self, space: &str, peer: &str) -> bool {
        spaces::shared(&self.ctx.store, space, &self.me, peer)
    }

    /// Whether `meta` may go to or come from `peer` right now.
    fn open_to(&self, meta: &DocMeta, peer: &str) -> bool {
        self.shared(&meta.space, peer)
            || (meta.id == meta.space
                && spaces::farewell(&self.ctx.store, &meta.space, &self.me, peer))
    }

    fn send(&self, peer: &str, msg: &Msg, body: &[u8]) {
        let Some(state) = self.peers.get(peer) else {
            return;
        };
        let message = match wire::encode(msg, body) {
            Ok(message) => message,
            Err(e) => return tracing::warn!("could not encode: {e}"),
        };
        if message.len() <= 2 * BATCH {
            let _ = state.out.send(message);
            return;
        }
        let pieces = message.len().div_ceil(BATCH);
        for (i, piece) in message.chunks(BATCH).enumerate() {
            let part = Msg::Part {
                last: i + 1 == pieces,
            };
            if let Ok(part) = wire::encode(&part, piece) {
                let _ = state.out.send(part);
            }
        }
    }

    fn send_summary(&self, peer: &str, only: Option<&str>) {
        let mut items = Vec::new();
        for space in self.ctx.store.spaces() {
            if only.is_some_and(|o| o != space.id) || !self.shared(&space.id, peer) {
                continue;
            }
            for meta in self.ctx.store.docs(&space.id) {
                let vv = self.ctx.store.version(&meta.id).unwrap_or_default();
                items.push((meta, vv));
            }
        }
        let mut rest = items.into_iter().peekable();
        loop {
            let mut docs = Vec::new();
            let mut body = Vec::new();
            for (meta, vv) in rest.by_ref().take(SUMMARY_ITEMS) {
                docs.push(Item {
                    meta,
                    vv: vv.len(),
                    data: 0,
                });
                body.extend_from_slice(&vv);
            }
            let more = rest.peek().is_some();
            self.send(peer, &Msg::Summary { docs, more }, &body);
            if !more {
                return;
            }
        }
    }

    /// Sends `peer` whatever it lacks of these documents.
    fn push(&mut self, peer: &str, ids: &[String]) {
        if !self.peers.get(peer).is_some_and(|p| p.synced) {
            return;
        }
        let mut metas: Vec<DocMeta> = ids
            .iter()
            .filter_map(|id| self.ctx.store.meta(id))
            .filter(|meta| self.open_to(meta, peer))
            .collect();
        // A space before what is in it: the other side judges the rest by it.
        metas.sort_by(|a, b| {
            (a.kind != SPACE_KIND, a.created, &a.id).cmp(&(b.kind != SPACE_KIND, b.created, &b.id))
        });
        let mut docs = Vec::new();
        let mut body = Vec::new();
        for meta in metas {
            match self.lacking(peer, &meta) {
                Ok(Some((vv, data))) => {
                    body.extend_from_slice(&vv);
                    body.extend_from_slice(&data);
                    docs.push(Item {
                        meta,
                        vv: vv.len(),
                        data: data.len(),
                    });
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("could not read {}: {e}", meta.id),
            }
            if body.len() >= BATCH {
                let docs = std::mem::take(&mut docs);
                self.send(peer, &Msg::Docs { docs }, &std::mem::take(&mut body));
            }
        }
        if !docs.is_empty() {
            self.send(peer, &Msg::Docs { docs }, &body);
        }
    }

    /// The version and update to send of a document, unless the peer has it all; marks it sent.
    fn lacking(&mut self, peer: &str, meta: &DocMeta) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let mine_bytes = self.ctx.store.version(&meta.id)?;
        let mine = VersionVector::decode(&mine_bytes)?;
        let Some(state) = self.peers.get_mut(peer) else {
            return Ok(None);
        };
        let deleted = meta.deleted.is_some();
        let held = state.held.get(&meta.id);
        if held.is_some_and(|h| h.deleted == deleted && h.vv.includes_vv(&mine)) {
            return Ok(None);
        }
        let since = held.map(|h| h.vv.encode()).unwrap_or_default();
        let data = self.ctx.store.export_since(&meta.id, &since)?;
        record(&mut state.held, meta, &mine);
        Ok(Some((mine_bytes, data)))
    }

    fn changed(&mut self, ids: BTreeSet<String>) {
        let mut plain = Vec::new();
        for id in ids {
            let Some(meta) = self.ctx.store.meta(&id) else {
                continue;
            };
            match meta.kind.as_str() {
                SPACE_KIND => self.space_changed(&meta.space),
                kind => {
                    if kind == "file" {
                        self.blobs.check(&self.ctx.store, &id);
                    }
                    plain.push(id);
                }
            }
        }
        if !plain.is_empty() {
            for peer in self.peers.keys().cloned().collect::<Vec<_>>() {
                self.push(&peer, &plain);
            }
        }
        self.ask_blobs();
    }

    fn set_own_name(&self, space: &str) {
        if !self.name.is_empty()
            && let Err(e) = spaces::set_own_name(&self.ctx.store, space, &self.me, &self.name)
        {
            tracing::warn!("could not write our name: {e}");
        }
    }

    /// A space changed: perhaps only its name, perhaps who is in it.
    fn space_changed(&mut self, space: &str) {
        self.set_own_name(space);
        let members: BTreeSet<String> = self
            .ctx
            .store
            .space(space)
            .map(|s| s.members.into_keys().collect())
            .unwrap_or_default();
        let new_people = self
            .members
            .insert(space.to_owned(), members.clone())
            .is_none_or(|before| !members.is_subset(&before));
        for peer in self.peers.keys().cloned().collect::<Vec<_>>() {
            if new_people && self.shared(space, &peer) {
                // Send them all of it, and ask for what they have that we do not.
                let all: Vec<String> = self
                    .ctx
                    .store
                    .docs(space)
                    .into_iter()
                    .map(|m| m.id)
                    .collect();
                self.push(&peer, &all);
                if self.peers.get(&peer).is_some_and(|p| p.synced) {
                    self.send_summary(&peer, Some(space));
                }
            } else {
                self.push(&peer, &[space.to_owned()]);
            }
        }
    }

    fn message(&mut self, peer: &str, topic: &str, data: &[u8]) -> Result<()> {
        if topic != TOPIC && topic != LINK_UP {
            return Ok(());
        }
        if !self.is_friend(peer) {
            return Ok(());
        }
        if self.me.is_empty() {
            self.friends_changed();
        }
        if topic == LINK_UP {
            self.up(peer);
            return Ok(());
        }
        if !self.peers.contains_key(peer) {
            self.up(peer);
        }
        let (msg, body) = wire::decode(data)?;
        let Msg::Part { last } = msg else {
            return self.handle(peer, msg, body);
        };
        let Some(state) = self.peers.get_mut(peer) else {
            return Ok(());
        };
        if state.parts.len() + body.len() > MAX_JOINED {
            state.parts = Vec::new();
            bail!("message too large");
        }
        state.parts.extend_from_slice(body);
        if last {
            let whole = std::mem::take(&mut state.parts);
            let (msg, body) = wire::decode(&whole)?;
            self.handle(peer, msg, body)?;
        }
        Ok(())
    }

    fn handle(&mut self, peer: &str, msg: Msg, mut body: &[u8]) -> Result<()> {
        match msg {
            Msg::Summary { docs, more } => {
                let Some(state) = self.peers.get_mut(peer) else {
                    return Ok(());
                };
                for item in docs {
                    let vv = version(wire::take(&mut body, item.vv)?)?;
                    state.summary.push((item.meta, vv));
                }
                if !more {
                    self.summarised(peer);
                }
            }
            Msg::Docs { docs } => {
                for item in docs {
                    let vv = version(wire::take(&mut body, item.vv)?)?;
                    let data = wire::take(&mut body, item.data)?;
                    if let Err(e) = self.receive(peer, item.meta, &vv, data) {
                        tracing::warn!("refused a document from {peer}: {e}");
                    }
                }
                self.ask_blobs();
            }
            Msg::Get {
                space,
                hash,
                offset,
            } => {
                let found = self
                    .shared(&space, peer)
                    .then(|| blobs::read(&self.ctx.store, &space, &hash, offset))
                    .flatten();
                match found {
                    Some((total, data)) => {
                        let msg = Msg::Chunk {
                            space,
                            hash,
                            offset,
                            total,
                        };
                        self.send(peer, &msg, &data);
                    }
                    None => self.send(peer, &Msg::Missing { hash }, &[]),
                }
            }
            Msg::Chunk {
                hash,
                offset,
                total,
                ..
            } => match self
                .blobs
                .take(&self.ctx.store, peer, &hash, offset, total, body)?
            {
                Took::More(space, offset) => {
                    let msg = Msg::Get {
                        space,
                        hash,
                        offset,
                    };
                    self.send(peer, &msg, &[]);
                }
                Took::Done(hash) => {
                    for other in self.peers.keys() {
                        if other != peer {
                            let have = Msg::Have { hash: hash.clone() };
                            self.send(other, &have, &[]);
                        }
                    }
                }
                Took::Nothing => {}
            },
            Msg::Missing { hash } => self.blobs.missing(peer, &hash),
            Msg::Have { hash } => {
                self.blobs.offered(&hash);
                self.ask_blobs();
            }
            Msg::Part { .. } => bail!("a part of a part"),
        }
        Ok(())
    }

    /// Their whole summary is here: remember it and send what they lack.
    fn summarised(&mut self, peer: &str) {
        let Some(state) = self.peers.get_mut(peer) else {
            return;
        };
        let summary = std::mem::take(&mut state.summary);
        let covered: HashSet<String> = summary.iter().map(|(m, _)| m.space.clone()).collect();
        state.synced = true;
        state.held.retain(|_, h| !covered.contains(&h.space));
        let allowed: Vec<_> = summary
            .into_iter()
            .filter(|(meta, _)| self.open_to(meta, peer))
            .collect();
        if let Some(state) = self.peers.get_mut(peer) {
            for (meta, vv) in allowed {
                record(&mut state.held, &meta, &vv);
            }
        }
        let mut ids = Vec::new();
        for space in self.ctx.store.spaces() {
            if self.shared(&space.id, peer) {
                ids.extend(self.ctx.store.docs(&space.id).into_iter().map(|m| m.id));
            } else if covered.contains(&space.id) {
                ids.push(space.id);
            }
        }
        self.push(peer, &ids);
        self.ask_blobs();
    }

    /// Takes a document from `peer`, if they may give it to us.
    fn receive(
        &mut self,
        peer: &str,
        mut meta: DocMeta,
        vv: &VersionVector,
        data: &[u8],
    ) -> Result<()> {
        let is_space = meta.kind == SPACE_KIND;
        if meta.space == PERSONAL
            || meta.id.starts_with(PERSONAL)
            || is_space != (meta.id == meta.space)
        {
            bail!("not a document that travels");
        }
        // Names of conversations are taken only for the two they name.
        if (meta.space.starts_with("dm-") && meta.space != spaces::direct_id(&self.me, peer))
            || (meta.id.starts_with("dm-") && !meta.id.starts_with(&meta.space))
        {
            bail!("a conversation of other people");
        }
        if self
            .ctx
            .store
            .meta(&meta.id)
            .is_some_and(|mine| mine.space != meta.space)
        {
            bail!("it belongs to another space");
        }
        let allowed = match self.ctx.store.space(&meta.space) {
            Some(_) if self.shared(&meta.space, peer) => true,
            // We are out of it: only one who was in it with us can bring us back.
            Some(mine) => {
                is_space
                    && mine.members.contains_key(peer)
                    && self.lets_us_in(Some(&meta.id), data, &meta.space, peer)?
            }
            None => {
                is_space
                    && meta.deleted.is_none()
                    && self.ctx.store.meta(&meta.space).is_none()
                    && self.lets_us_in(None, data, &meta.space, peer)?
            }
        };
        if !allowed {
            bail!("not a member of its space");
        }
        if is_space {
            // A space is never deleted from outside.
            meta.deleted = None;
        }
        self.ctx.store.accept_meta(&meta, peer)?;
        if !data.is_empty() {
            self.ctx
                .store
                .import(&meta.id, data, Origin::Peer(peer.to_owned()))?;
        }
        if let Some(state) = self.peers.get_mut(peer) {
            record(&mut state.held, &meta, vv);
        }
        if meta.kind == "file" {
            self.blobs.check(&self.ctx.store, &meta.id);
        }
        Ok(())
    }

    /// Whether a space document, with `data` applied to what we have of it, names both us and
    /// `peer` as members of a space we could have in common.
    fn lets_us_in(&self, mine: Option<&str>, data: &[u8], space: &str, peer: &str) -> Result<bool> {
        let doc = LoroDoc::new();
        if let Some(id) = mine {
            doc.import(&self.ctx.store.snapshot(id)?)?;
        }
        doc.import(data)?;
        let value = serde_json::to_value(doc.get_deep_value())?;
        let Ok(kind) = serde_json::from_value::<SpaceKind>(value["space"]["kind"].clone()) else {
            return Ok(false);
        };
        let info = cowork_core::SpaceInfo {
            id: space.to_owned(),
            name: String::new(),
            kind,
            members: Default::default(),
        };
        let member = |id: &str| value["members"].get(id).is_some();
        Ok(spaces::fits(&info, &self.me, peer) && member(&self.me) && member(peer))
    }

    fn ask_blobs(&mut self) {
        let synced: HashSet<String> = self
            .peers
            .iter()
            .filter(|(_, p)| p.synced)
            .map(|(id, _)| id.clone())
            .collect();
        let (store, me) = (&self.ctx.store, &self.me);
        let asks = self.blobs.ask(&synced, |space, peer| {
            spaces::shared(store, space, me, peer)
        });
        for (peer, space, hash, offset) in asks {
            let msg = Msg::Get {
                space,
                hash,
                offset,
            };
            self.send(&peer, &msg, &[]);
        }
    }
}

fn version(bytes: &[u8]) -> Result<VersionVector> {
    if bytes.is_empty() {
        return Ok(VersionVector::new());
    }
    Ok(VersionVector::decode(bytes)?)
}

/// Adds to what a peer is known to hold.
fn record(held: &mut HashMap<String, Held>, meta: &DocMeta, vv: &VersionVector) {
    let entry = held.entry(meta.id.clone()).or_insert_with(|| Held {
        space: meta.space.clone(),
        vv: VersionVector::new(),
        deleted: false,
    });
    entry.vv.merge(vv);
    entry.deleted |= meta.deleted.is_some();
}
