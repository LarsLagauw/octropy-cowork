//! Everything on this computer. Each document is one Loro document, kept as a snapshot plus an
//! append-only log of updates, so a crash loses nothing and a keystroke does not rewrite a file.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow, bail};
use loro::{ExportMode, LoroDoc, LoroValue, VersionVector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::now_ms;

/// The kind of the document that describes a space.
pub const SPACE_KIND: &str = "space";
/// Past this much log the next change writes a fresh snapshot.
const COMPACT_AT: u64 = 1 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocMeta {
    pub id: String,
    pub space: String,
    /// What the document is: `space`, `channel`, `document`, `task`, `file`, ...
    pub kind: String,
    pub created: u64,
    /// Set when somebody deleted it; the tombstone replicates like any other change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpaceKind {
    /// Only this person; never sent to anybody.
    Personal,
    /// A shared workspace with invited friends.
    Team,
    /// A conversation between two people.
    Direct,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceInfo {
    pub id: String,
    pub name: String,
    pub kind: SpaceKind,
    /// Peer id to display name.
    pub members: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Local,
    Peer(String),
}

#[derive(Debug, Clone)]
pub struct Change {
    pub doc: String,
    pub space: String,
    pub kind: String,
    pub origin: Origin,
}

struct Open {
    doc: LoroDoc,
    /// What is already on disk.
    saved: VersionVector,
}

struct Inner {
    metas: BTreeMap<String, DocMeta>,
    open: HashMap<String, Open>,
}

pub struct Store {
    root: PathBuf,
    inner: Mutex<Inner>,
    changes: broadcast::Sender<Change>,
}

/// Ids become file names, so only a plain alphabet is let through: a peer must not be able to
/// name a path.
pub fn check_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok { Ok(()) } else { bail!("bad id") }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

impl Store {
    pub fn open(root: impl Into<PathBuf>) -> Result<Arc<Self>> {
        let root = root.into();
        fs::create_dir_all(root.join("docs"))?;
        fs::create_dir_all(root.join("blobs"))?;
        let metas = match fs::read(root.join("meta.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("meta.json")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        let (changes, _) = broadcast::channel(4096);
        let inner = Mutex::new(Inner { metas, open: HashMap::new() });
        Ok(Arc::new(Self { root, inner, changes }))
    }

    /// Every change made here or by a peer.
    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.changes.subscribe()
    }

    pub fn meta(&self, id: &str) -> Option<DocMeta> {
        self.inner.lock().unwrap().metas.get(id).cloned()
    }

    /// Documents of a space, tombstones included, oldest first.
    pub fn docs(&self, space: &str) -> Vec<DocMeta> {
        let inner = self.inner.lock().unwrap();
        let mut docs: Vec<_> = inner.metas.values().filter(|m| m.space == space).cloned().collect();
        docs.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        docs
    }

    /// Live documents of one kind across every space.
    pub fn of_kind(&self, kind: &str) -> Vec<DocMeta> {
        let inner = self.inner.lock().unwrap();
        inner.metas.values().filter(|m| m.kind == kind && m.deleted.is_none()).cloned().collect()
    }

    pub fn create(&self, id: &str, space: &str, kind: &str) -> Result<DocMeta> {
        check_id(id)?;
        check_id(space)?;
        let meta = DocMeta {
            id: id.to_owned(),
            space: space.to_owned(),
            kind: kind.to_owned(),
            created: now_ms(),
            deleted: None,
        };
        let mut inner = self.inner.lock().unwrap();
        if inner.metas.contains_key(id) {
            bail!("document exists");
        }
        inner.metas.insert(id.to_owned(), meta.clone());
        self.save_metas(&inner)?;
        drop(inner);
        self.announce(&meta, Origin::Local);
        Ok(meta)
    }

    pub fn delete(&self, id: &str, origin: Origin) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let meta = inner.metas.get_mut(id).ok_or_else(|| anyhow!("no such document"))?;
        if meta.deleted.is_some() {
            return Ok(());
        }
        meta.deleted = Some(now_ms());
        let meta = meta.clone();
        self.save_metas(&inner)?;
        drop(inner);
        self.announce(&meta, origin);
        Ok(())
    }

    /// Shares a document of the personal space: it moves into `space`, whose members then get it.
    /// Never the other way, because what others have cannot be taken back.
    pub fn share(&self, id: &str, space: &str) -> Result<()> {
        check_id(space)?;
        let mut inner = self.inner.lock().unwrap();
        let meta = inner.metas.get_mut(id).ok_or_else(|| anyhow!("no such document"))?;
        if meta.space == space {
            return Ok(());
        }
        if meta.space != "personal" {
            bail!("this is already shared elsewhere");
        }
        meta.space = space.to_owned();
        let meta = meta.clone();
        self.save_metas(&inner)?;
        drop(inner);
        self.announce(&meta, Origin::Local);
        Ok(())
    }

    /// Takes a peer's description of a document. The caller has already checked that the peer may
    /// write to `meta.space`. A document never moves between spaces, and a deletion is never undone.
    pub fn accept_meta(&self, meta: &DocMeta, peer: &str) -> Result<()> {
        check_id(&meta.id)?;
        check_id(&meta.space)?;
        let mut inner = self.inner.lock().unwrap();
        match inner.metas.get_mut(&meta.id) {
            Some(mine) if mine.space != meta.space => bail!("document belongs to another space"),
            Some(mine) if mine.deleted.is_none() && meta.deleted.is_some() => {
                mine.deleted = meta.deleted;
            }
            Some(_) => return Ok(()),
            None => {
                inner.metas.insert(meta.id.clone(), meta.clone());
            }
        }
        self.save_metas(&inner)?;
        drop(inner);
        self.announce(meta, Origin::Peer(peer.to_owned()));
        Ok(())
    }

    /// Reads a document.
    pub fn read<R>(&self, id: &str, f: impl FnOnce(&LoroDoc) -> R) -> Result<R> {
        let mut inner = self.inner.lock().unwrap();
        let open = self.load(&mut inner, id)?;
        Ok(f(&open.doc))
    }

    /// Changes a document: what `f` does is committed, written and announced.
    pub fn write<R>(&self, id: &str, f: impl FnOnce(&LoroDoc) -> Result<R>) -> Result<R> {
        let mut inner = self.inner.lock().unwrap();
        let meta = inner.metas.get(id).cloned().ok_or_else(|| anyhow!("no such document"))?;
        let open = self.load(&mut inner, id)?;
        let out = f(&open.doc)?;
        open.doc.commit();
        let changed = self.persist(id, open)?;
        drop(inner);
        if changed {
            self.announce(&meta, Origin::Local);
        }
        Ok(out)
    }

    /// Merges Loro updates or a snapshot, from a peer or from the app's own page.
    pub fn import(&self, id: &str, bytes: &[u8], origin: Origin) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let meta = inner.metas.get(id).cloned().ok_or_else(|| anyhow!("no such document"))?;
        let open = self.load(&mut inner, id)?;
        open.doc.import(bytes)?;
        let changed = self.persist(id, open)?;
        drop(inner);
        if changed {
            self.announce(&meta, origin);
        }
        Ok(())
    }

    /// The encoded version vector: what this computer has of a document.
    pub fn version(&self, id: &str) -> Result<Vec<u8>> {
        self.read(id, |doc| doc.oplog_vv().encode())
    }

    /// Everything a holder of `since` is missing (everything, when empty).
    pub fn export_since(&self, id: &str, since: &[u8]) -> Result<Vec<u8>> {
        let vv = if since.is_empty() { VersionVector::new() } else { VersionVector::decode(since)? };
        self.read(id, |doc| doc.export(ExportMode::updates(&vv)))?.map_err(Into::into)
    }

    pub fn snapshot(&self, id: &str) -> Result<Vec<u8>> {
        self.read(id, |doc| doc.export(ExportMode::Snapshot))?.map_err(Into::into)
    }

    /// A document as JSON, for reading.
    pub fn json(&self, id: &str) -> Result<serde_json::Value> {
        let value: LoroValue = self.read(id, |doc| doc.get_deep_value())?;
        Ok(serde_json::to_value(value)?)
    }

    pub fn put_blob(&self, bytes: &[u8]) -> Result<String> {
        let hash = hex::encode(Sha256::digest(bytes));
        let path = self.root.join("blobs").join(&hash);
        if !path.exists() {
            write_atomic(&path, bytes)?;
        }
        Ok(hash)
    }

    pub fn blob_path(&self, hash: &str) -> Result<PathBuf> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("bad hash");
        }
        Ok(self.root.join("blobs").join(hash))
    }

    pub fn blob(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        match fs::read(self.blob_path(hash)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn announce(&self, meta: &DocMeta, origin: Origin) {
        let _ = self.changes.send(Change {
            doc: meta.id.clone(),
            space: meta.space.clone(),
            kind: meta.kind.clone(),
            origin,
        });
    }

    fn save_metas(&self, inner: &Inner) -> Result<()> {
        write_atomic(&self.root.join("meta.json"), &serde_json::to_vec(&inner.metas)?)
    }

    fn load<'a>(&self, inner: &'a mut Inner, id: &str) -> Result<&'a mut Open> {
        check_id(id)?;
        if !inner.metas.contains_key(id) {
            bail!("no such document");
        }
        if !inner.open.contains_key(id) {
            let doc = LoroDoc::new();
            if let Ok(snapshot) = fs::read(self.path(id, "loro")) {
                doc.import(&snapshot)?;
            }
            if let Ok(log) = fs::read(self.path(id, "log")) {
                let mut rest = &log[..];
                while rest.len() >= 4 {
                    let len = u32::from_le_bytes(rest[..4].try_into()?) as usize;
                    // A record cut short by a crash is the last one; everything before it stands.
                    let Some(record) = rest.get(4..4 + len) else { break };
                    doc.import(record)?;
                    rest = &rest[4 + len..];
                }
            }
            let saved = doc.oplog_vv();
            inner.open.insert(id.to_owned(), Open { doc, saved });
        }
        inner.open.get_mut(id).ok_or_else(|| anyhow!("not open"))
    }

    fn path(&self, id: &str, ext: &str) -> PathBuf {
        self.root.join("docs").join(format!("{id}.{ext}"))
    }

    /// Appends what is new since the last write; says whether anything was.
    fn persist(&self, id: &str, open: &mut Open) -> Result<bool> {
        let now = open.doc.oplog_vv();
        if now == open.saved {
            return Ok(false);
        }
        let update = open.doc.export(ExportMode::updates(&open.saved))?;
        let log = self.path(id, "log");
        let mut file = fs::OpenOptions::new().create(true).append(true).open(&log)?;
        let mut record = (update.len() as u32).to_le_bytes().to_vec();
        record.extend_from_slice(&update);
        file.write_all(&record)?;
        open.saved = now;
        if file.metadata()?.len() > COMPACT_AT {
            write_atomic(&self.path(id, "loro"), &open.doc.export(ExportMode::Snapshot)?)?;
            fs::remove_file(log)?;
        }
        Ok(true)
    }

    // ---- spaces ----

    pub fn create_space(
        &self,
        id: &str,
        name: &str,
        kind: SpaceKind,
        members: &[(String, String)],
    ) -> Result<()> {
        if self.meta(id).is_none() {
            self.create(id, id, SPACE_KIND)?;
        }
        self.write(id, |doc| {
            let map = doc.get_map("space");
            map.insert("name", name)?;
            map.insert("kind", serde_json::to_value(kind)?.as_str().unwrap_or("team"))?;
            let list = doc.get_map("members");
            for (peer, member) in members {
                list.insert(peer, member.as_str())?;
            }
            Ok(())
        })
    }

    pub fn space(&self, id: &str) -> Option<SpaceInfo> {
        let meta = self.meta(id)?;
        if meta.kind != SPACE_KIND || meta.deleted.is_some() {
            return None;
        }
        let value = self.json(id).ok()?;
        let name = value["space"]["name"].as_str().unwrap_or_default().to_owned();
        let kind = serde_json::from_value(value["space"]["kind"].clone()).ok()?;
        let members = value["members"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        Some(SpaceInfo { id: id.to_owned(), name, kind, members })
    }

    pub fn spaces(&self) -> Vec<SpaceInfo> {
        self.of_kind(SPACE_KIND).iter().filter_map(|m| self.space(&m.id)).collect()
    }

    /// Whether `peer` may read and write a space: it names them as a member and it is not personal.
    pub fn is_member(&self, space: &str, peer: &str) -> bool {
        self.space(space)
            .is_some_and(|s| s.kind != SpaceKind::Personal && s.members.contains_key(peer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_reopening_and_syncs() {
        let dir = std::env::temp_dir().join(format!("cowork-store-{}", std::process::id()));
        let a = Store::open(dir.join("a")).unwrap();
        a.create_space("s1", "Team", SpaceKind::Team, &[("x".into(), "X".into())]).unwrap();
        a.create("d1", "s1", "document").unwrap();
        a.write("d1", |d| Ok(d.get_text("t").insert(0, "hello")?)).unwrap();
        drop(a);
        let a = Store::open(dir.join("a")).unwrap();
        assert_eq!(a.json("d1").unwrap()["t"], "hello");
        assert!(a.is_member("s1", "x") && !a.is_member("s1", "y"));

        let b = Store::open(dir.join("b")).unwrap();
        for meta in a.docs("s1") {
            b.accept_meta(&meta, "x").unwrap();
            let missing = a.export_since(&meta.id, &b.version(&meta.id).unwrap()).unwrap();
            b.import(&meta.id, &missing, Origin::Peer("x".into())).unwrap();
        }
        assert_eq!(b.json("d1").unwrap()["t"], "hello");
        assert_eq!(b.space("s1").unwrap().name, "Team");
        fs::remove_dir_all(dir).ok();
    }
}
