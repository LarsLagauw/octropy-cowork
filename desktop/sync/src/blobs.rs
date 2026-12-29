//! The files of `file` documents. A document travels like any other; the bytes it names are asked
//! for in pieces from somebody who shares its space, and a download cut off is carried on.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use cowork_core::Store;
use sha2::{Digest, Sha256};

pub const CHUNK: usize = 1024 * 1024;
const MAX_FILE: u64 = 16 << 30;
/// How long a piece may take before somebody else is asked.
const PATIENCE: Duration = Duration::from_secs(60);
const LATER: Duration = Duration::from_secs(5);

/// The hash of the file a `file` document names, when the document is alive.
pub fn hash_of(store: &Store, doc: &str) -> Option<(String, String)> {
    let meta = store
        .meta(doc)
        .filter(|m| m.kind == "file" && m.deleted.is_none())?;
    let hash = store.json(doc).ok()?["file"]["hash"].as_str()?.to_owned();
    Some((meta.space, hash))
}

struct Want {
    space: String,
    from: Option<String>,
    at: Instant,
}

pub struct Blobs {
    wants: HashMap<String, Want>,
    partial: PathBuf,
}

/// What came of a piece.
pub enum Took {
    /// Ask the same computer for the piece at this offset.
    More(String, u64),
    Done(String),
    Nothing,
}

impl Blobs {
    pub fn new(partial: PathBuf) -> Self {
        Self {
            wants: HashMap::new(),
            partial,
        }
    }

    /// Notes the file of `doc` as missing when it is.
    pub fn check(&mut self, store: &Store, doc: &str) {
        let Some((space, hash)) = hash_of(store, doc) else {
            return;
        };
        if store.blob_path(&hash).is_ok_and(|p| !p.exists()) {
            self.wants.entry(hash).or_insert(Want {
                space,
                from: None,
                at: Instant::now(),
            });
        }
    }

    fn have(&self, hash: &str) -> u64 {
        fs::metadata(self.partial.join(hash))
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// The files to ask for now, and of whom: `(peer, space, hash, offset)`. `shares` says whether
    /// a space is in common with a connected computer.
    pub fn ask(
        &mut self,
        peers: &HashSet<String>,
        shares: impl Fn(&str, &str) -> bool,
    ) -> Vec<(String, String, String, u64)> {
        let now = Instant::now();
        let mut asks = Vec::new();
        for (hash, want) in &mut self.wants {
            if want.from.is_some() && now.duration_since(want.at) > PATIENCE {
                want.from = None;
            }
            if want.from.is_some() || now < want.at {
                continue;
            }
            // Not always the same one first: the last may not have had it.
            let mut able = peers
                .iter()
                .filter(|p| shares(&want.space, p))
                .collect::<Vec<_>>();
            able.sort();
            let turn = now.elapsed().subsec_nanos() as usize + hash.len();
            let Some(peer) = able.get(turn % able.len().max(1)) else {
                continue;
            };
            want.from = Some((*peer).clone());
            want.at = now;
            asks.push(((*peer).clone(), want.space.clone(), hash.clone()));
        }
        asks.into_iter()
            .map(|(peer, space, hash)| {
                let offset = self.have(&hash);
                (peer, space, hash, offset)
            })
            .collect()
    }

    /// Takes a piece of a file that was asked of `peer`.
    pub fn take(
        &mut self,
        store: &Store,
        peer: &str,
        hash: &str,
        offset: u64,
        total: u64,
        data: &[u8],
    ) -> Result<Took> {
        let have = self.have(hash);
        let Some(want) = self.wants.get_mut(hash) else {
            return Ok(Took::Nothing);
        };
        if want.from.as_deref() != Some(peer) || offset != have {
            return Ok(Took::Nothing);
        }
        if total > MAX_FILE || offset + data.len() as u64 > total || (data.is_empty() && total > 0)
        {
            bail!("a piece that does not fit");
        }
        let target = store.blob_path(hash)?;
        fs::create_dir_all(&self.partial)?;
        let part = self.partial.join(hash);
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)?
            .write_all(data)?;
        let have = offset + data.len() as u64;
        if have < total {
            want.at = Instant::now();
            return Ok(Took::More(want.space.clone(), have));
        }
        let mut digest = Sha256::new();
        let mut file = fs::File::open(&part)?;
        let mut buffer = vec![0; CHUNK];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
        }
        if hex::encode(digest.finalize()) != hash {
            fs::remove_file(&part)?;
            want.from = None;
            want.at = Instant::now() + LATER;
            return Ok(Took::Nothing);
        }
        fs::rename(&part, target)?;
        self.wants.remove(hash);
        Ok(Took::Done(hash.to_owned()))
    }

    pub fn missing(&mut self, peer: &str, hash: &str) {
        if let Some(want) = self.wants.get_mut(hash)
            && want.from.as_deref() == Some(peer)
        {
            want.from = None;
            want.at = Instant::now() + LATER;
        }
    }

    pub fn offered(&mut self, hash: &str) {
        if let Some(want) = self.wants.get_mut(hash)
            && want.from.is_none()
        {
            want.at = Instant::now();
        }
    }

    pub fn gone(&mut self, peer: &str) {
        for want in self.wants.values_mut() {
            if want.from.as_deref() == Some(peer) {
                want.from = None;
            }
        }
    }
}

/// A piece of a file of `space`, if a live document of that space names it and it is here. Without
/// the first check a member could ask for anything on this computer by its hash.
pub fn read(store: &Store, space: &str, hash: &str, offset: u64) -> Option<(u64, Vec<u8>)> {
    let named = store
        .docs(space)
        .iter()
        .any(|meta| hash_of(store, &meta.id).is_some_and(|(_, h)| h == hash));
    if !named {
        return None;
    }
    let mut file = fs::File::open(store.blob_path(hash).ok()?).ok()?;
    let total = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut data = Vec::new();
    file.take(CHUNK as u64).read_to_end(&mut data).ok()?;
    Some((total, data))
}
