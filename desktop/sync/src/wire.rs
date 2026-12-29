//! What two computers say to each other on the `sync` topic: `u32 length, JSON header, body`.

use anyhow::{Result, anyhow};
use cowork_core::DocMeta;
use serde::{Deserialize, Serialize};

pub const TOPIC: &str = "sync";
/// Messages are kept near this size; one larger is cut into [`Msg::Part`]s.
pub const BATCH: usize = 4 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Msg {
    /// What the sender holds of the spaces it has in common with the receiver, who then sends what
    /// is missing. The body is the version vectors, end to end.
    Summary {
        docs: Vec<Item>,
        more: bool,
    },
    /// Documents. The body is, for each, its version vector and then the update.
    Docs {
        docs: Vec<Item>,
    },
    Get {
        space: String,
        hash: String,
        offset: u64,
    },
    /// The body is the bytes of the file from `offset`.
    Chunk {
        space: String,
        hash: String,
        offset: u64,
        total: u64,
    },
    Missing {
        hash: String,
    },
    /// A file asked for earlier can now be had here.
    Have {
        hash: String,
    },
    /// A piece of a message too large to send in one.
    Part {
        last: bool,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Item {
    pub meta: DocMeta,
    /// The length of the version vector in the body.
    pub vv: usize,
    /// The length of the update in the body.
    #[serde(default)]
    pub data: usize,
}

pub fn encode(msg: &Msg, body: &[u8]) -> Result<Vec<u8>> {
    let head = serde_json::to_vec(msg)?;
    let mut out = Vec::with_capacity(4 + head.len() + body.len());
    out.extend_from_slice(&(head.len() as u32).to_le_bytes());
    out.extend_from_slice(&head);
    out.extend_from_slice(body);
    Ok(out)
}

pub fn decode(bytes: &[u8]) -> Result<(Msg, &[u8])> {
    let short = || anyhow!("short message");
    let len = u32::from_le_bytes(bytes.get(..4).ok_or_else(short)?.try_into()?) as usize;
    let head = bytes.get(4..4 + len).ok_or_else(short)?;
    Ok((serde_json::from_slice(head)?, &bytes[4 + len..]))
}

/// The next `len` bytes of a body.
pub fn take<'a>(body: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (head, tail) = body
        .split_at_checked(len)
        .ok_or_else(|| anyhow!("short message"))?;
    *body = tail;
    Ok(head)
}
