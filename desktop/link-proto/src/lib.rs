//! What the app and the network program say to each other over the child process's stdin and
//! stdout. The network program is separate from the app and may be replaced: this is all it needs.
//!
//! Each frame is `u32 (big endian) length`, one kind byte, then `length - 1` bytes of payload:
//! - kind 1: JSON, a [`Command`] (app to network) or an [`Event`] (network to app);
//! - kind 2: a reliable message: `u32 id, u8 n, peer[n], u8 m, topic[m], data`;
//! - kind 3: a datagram: `u8 n, peer[n], data`.
//!
//! A [`Command`] and a message sent by the app carry an `id` that [`Event::Done`] answers. A message
//! that arrives has id 0. The network program ends when its stdin closes.

use std::io::{Error, ErrorKind, Result};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The most a reliable message carries.
pub const MAX_MESSAGE: usize = 8 * 1024 * 1024;
/// The most a datagram carries.
pub const MAX_DATAGRAM: usize = 1200;
/// The largest picture of a person, in bytes.
pub const MAX_PICTURE: usize = 512 * 1024;
const MAX_FRAME: usize = MAX_MESSAGE + 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    /// The id other people know you by: your account's, the same on every computer linked to it.
    pub id: String,
    pub name: String,
    /// The friend code to hand to somebody who should be able to add this computer.
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum FriendState {
    Friend,
    /// They asked; answer with [`Command::Respond`] using this id.
    #[serde(rename_all = "camelCase")]
    Incoming {
        request_id: String,
        note: String,
    },
    /// We asked and they have not answered.
    Outgoing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    pub id: String,
    pub name: String,
    /// Their app is running and connected to this one.
    pub online: bool,
    #[serde(flatten)]
    pub state: FriendState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Command {
    AddFriend {
        id: u32,
        code: String,
        note: String,
    },
    Respond {
        id: u32,
        request: String,
        accept: bool,
    },
    RemoveFriend {
        id: u32,
        peer: String,
    },
    /// Replaces the name and the picture (a PNG or JPEG of at most [`MAX_PICTURE`]; none removes
    /// it).
    SetProfile {
        id: u32,
        name: String,
        #[serde(with = "optional_base64", default)]
        picture: Option<Vec<u8>>,
    },
    /// A friend's picture, or this computer's own.
    Picture {
        id: u32,
        peer: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "camelCase")]
pub enum Event {
    Me {
        me: Me,
    },
    /// The whole list, whenever anything in it changes.
    Friends {
        friends: Vec<Friend>,
    },
    /// A connection to a friend's app is up (again): anything sent over an earlier one may be lost.
    Connected {
        peer: String,
    },
    Done {
        id: u32,
        error: Option<String>,
        /// The answer to [`Command::Picture`].
        #[serde(with = "optional_base64", default)]
        picture: Option<Vec<u8>>,
    },
}

#[derive(Debug, Clone)]
pub enum Frame<T> {
    Json(T),
    Message {
        id: u32,
        peer: String,
        topic: String,
        data: Vec<u8>,
    },
    Datagram {
        peer: String,
        data: Vec<u8>,
    },
}

impl<T: Serialize> Frame<T> {
    /// The frame as bytes. Peers and topics longer than 255 bytes are cut.
    pub fn encode(&self) -> Result<Vec<u8>> {
        fn short(out: &mut Vec<u8>, text: &str) {
            let len = text.len().min(u8::MAX as usize);
            out.push(len as u8);
            out.extend_from_slice(&text.as_bytes()[..len]);
        }
        let mut out = vec![0; 4];
        match self {
            Frame::Json(value) => {
                out.push(1);
                serde_json::to_writer(&mut out, value)?;
            }
            Frame::Message {
                id,
                peer,
                topic,
                data,
            } => {
                out.push(2);
                out.extend_from_slice(&id.to_be_bytes());
                short(&mut out, peer);
                short(&mut out, topic);
                out.extend_from_slice(data);
            }
            Frame::Datagram { peer, data } => {
                out.push(3);
                short(&mut out, peer);
                out.extend_from_slice(data);
            }
        }
        let len = out.len() - 4;
        if len > MAX_FRAME {
            return Err(Error::new(ErrorKind::InvalidInput, "frame too large"));
        }
        out[..4].copy_from_slice(&(len as u32).to_be_bytes());
        Ok(out)
    }
}

impl<T: DeserializeOwned> Frame<T> {
    /// The next frame, or `None` when the other side closed the pipe.
    pub async fn read(from: &mut (impl AsyncRead + Unpin)) -> Result<Option<Self>> {
        let mut len = [0; 4];
        match from.read_exact(&mut len).await {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(bad());
        }
        let kind = from.read_u8().await?;
        let mut body = vec![0; len - 1];
        from.read_exact(&mut body).await?;
        let mut rest = &body[..];
        Ok(Some(match kind {
            1 => Frame::Json(serde_json::from_slice(rest)?),
            2 => {
                let id = u32::from_be_bytes(take(&mut rest, 4)?.try_into().map_err(|_| bad())?);
                let peer = short_text(&mut rest)?;
                let topic = short_text(&mut rest)?;
                Frame::Message {
                    id,
                    peer,
                    topic,
                    data: rest.to_vec(),
                }
            }
            3 => {
                let peer = short_text(&mut rest)?;
                Frame::Datagram {
                    peer,
                    data: rest.to_vec(),
                }
            }
            _ => return Err(bad()),
        }))
    }
}

fn bad() -> Error {
    Error::new(ErrorKind::InvalidData, "bad frame")
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(n).ok_or_else(bad)?;
    *rest = tail;
    Ok(head)
}

fn short_text(rest: &mut &[u8]) -> Result<String> {
    let n = take(rest, 1)?[0] as usize;
    String::from_utf8(take(rest, n)?.to_vec()).map_err(|_| bad())
}

mod optional_base64 {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(value: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(bytes) => s.serialize_str(&STANDARD.encode(bytes)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|text| STANDARD.decode(text).map_err(D::Error::custom))
            .transpose()
    }
}
