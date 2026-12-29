//! The [`Link`] of the real app: a separate network program is run as a child process and spoken to
//! over its stdin and stdout with [`cowork_link_proto`]. It is started again when it dies.
//!
//! `COWORK_BRIDGE` names the program; without it, `octropy-bridge` beside the app is used.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use bytes::Bytes;
use cowork_core::{Friend, FriendState, Link, LinkEvent, Me};
use cowork_link_proto as proto;
use cowork_link_proto::{Command, Event, Frame, MAX_DATAGRAM, MAX_MESSAGE, MAX_PICTURE};
use futures_util::future::BoxFuture;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc, oneshot};

/// Topics under this belong to the link itself, so a friend cannot send one.
const LINK_TOPICS: &str = "link/";
/// The topic of the message a link sends itself when a connection to a friend is up again, so that
/// whoever keeps state about that friend starts over.
pub const LINK_UP: &str = "link/up";
/// How long the network program may take over anything but a message.
const ANSWER_WAIT: Duration = Duration::from_secs(60);

type Answer = Result<Option<Vec<u8>>, String>;

#[derive(Default)]
struct State {
    me: Option<Me>,
    friends: Vec<Friend>,
    waiting: HashMap<u32, oneshot::Sender<Answer>>,
    last_id: u32,
}

struct Shared {
    state: Mutex<State>,
    events: broadcast::Sender<LinkEvent>,
}

pub struct BridgeLink {
    shared: Arc<Shared>,
    to_bridge: mpsc::UnboundedSender<Vec<u8>>,
}

impl BridgeLink {
    /// Runs the network program. Needs a tokio runtime.
    pub fn start() -> Arc<Self> {
        let program = std::env::var_os("COWORK_BRIDGE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let beside = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from))
                    .unwrap_or_default();
                beside.join("octropy-bridge")
            });
        Self::with_program(program, Vec::new())
    }

    /// Runs `program` with `env` added to this process's environment.
    pub fn with_program(program: PathBuf, env: Vec<(String, String)>) -> Arc<Self> {
        let (events, _) = broadcast::channel(4096);
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            events,
        });
        let (to_bridge, from_app) = mpsc::unbounded_channel();
        tokio::spawn(supervise(Arc::downgrade(&shared), program, env, from_app));
        Arc::new(Self { shared, to_bridge })
    }

    /// Writes a frame now, so that frames leave in the order of the calls, and gives the answer
    /// to it later.
    fn ask(&self, build: impl FnOnce(u32) -> Frame<Command>) -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        let mut state = self.shared.state.lock().unwrap();
        state.last_id += 1;
        let id = state.last_id;
        match build(id).encode() {
            Ok(frame) => {
                state.waiting.insert(id, tx);
                if self.to_bridge.send(frame).is_err() {
                    state.waiting.remove(&id);
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
            }
        }
        rx
    }

    fn command(
        &self,
        build: impl FnOnce(u32) -> Command,
    ) -> BoxFuture<'static, Result<Option<Vec<u8>>>> {
        let answer = self.ask(|id| Frame::Json(build(id)));
        Box::pin(async move {
            let answer = tokio::time::timeout(ANSWER_WAIT, answer)
                .await
                .map_err(|_| anyhow!("the network program did not answer"))?;
            answer
                .map_err(|_| anyhow!("the network program stopped"))?
                .map_err(|e| anyhow!(e))
        })
    }

    fn done(&self, build: impl FnOnce(u32) -> Command) -> BoxFuture<'static, Result<()>> {
        let answer = self.command(build);
        Box::pin(async move { answer.await.map(drop) })
    }
}

impl Link for BridgeLink {
    fn me(&self) -> Option<Me> {
        self.shared.state.lock().unwrap().me.clone()
    }

    fn friends(&self) -> Vec<Friend> {
        self.shared.state.lock().unwrap().friends.clone()
    }

    fn events(&self) -> broadcast::Receiver<LinkEvent> {
        self.shared.events.subscribe()
    }

    fn send(&self, peer: &str, topic: &str, data: Vec<u8>) -> BoxFuture<'static, Result<()>> {
        if data.len() > MAX_MESSAGE || topic.len() > 255 || topic.starts_with(LINK_TOPICS) {
            return Box::pin(async { bail!("message too large or a reserved topic") });
        }
        let answer = self.ask(|id| Frame::Message {
            id,
            peer: peer.to_owned(),
            topic: topic.to_owned(),
            data,
        });
        Box::pin(async move {
            answer
                .await
                .map_err(|_| anyhow!("the network program stopped"))?
                .map(drop)
                .map_err(|e| anyhow!(e))
        })
    }

    fn send_datagram(&self, peer: &str, data: &[u8]) -> Result<()> {
        if data.len() > MAX_DATAGRAM {
            bail!("datagram too large");
        }
        let frame = Frame::<Command>::Datagram {
            peer: peer.to_owned(),
            data: data.to_vec(),
        };
        self.to_bridge
            .send(frame.encode()?)
            .map_err(|_| anyhow!("the network program stopped"))
    }

    fn add_friend(&self, code: &str, note: &str) -> BoxFuture<'static, Result<()>> {
        let (code, note) = (code.to_owned(), note.to_owned());
        self.done(|id| Command::AddFriend { id, code, note })
    }

    fn respond(&self, request_id: &str, accept: bool) -> BoxFuture<'static, Result<()>> {
        let request = request_id.to_owned();
        self.done(|id| Command::Respond {
            id,
            request,
            accept,
        })
    }

    fn remove_friend(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        let peer = id.to_owned();
        self.done(|id| Command::RemoveFriend { id, peer })
    }

    fn set_profile(&self, name: &str, avatar: Option<Vec<u8>>) -> BoxFuture<'static, Result<()>> {
        if avatar.as_ref().is_some_and(|a| a.len() > MAX_PICTURE) {
            return Box::pin(async { bail!("that picture is too large") });
        }
        let name = name.to_owned();
        self.done(|id| Command::SetProfile {
            id,
            name,
            picture: avatar,
        })
    }

    fn avatar(&self, id: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>>> {
        let peer = id.to_owned();
        self.command(|id| Command::Picture { id, peer })
    }
}

/// Runs the program for as long as the link is in use.
async fn supervise(
    shared: Weak<Shared>,
    program: PathBuf,
    env: Vec<(String, String)>,
    mut from_app: mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let mut wait = Duration::from_millis(500);
    loop {
        let started = Instant::now();
        let spawned = tokio::process::Command::new(&program)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        match spawned {
            Ok(mut child) => {
                let stdin = child.stdin.take();
                let stdout = child.stdout.take();
                if let (Some(mut stdin), Some(stdout)) = (stdin, stdout) {
                    let writing = async {
                        while let Some(frame) = from_app.recv().await {
                            if stdin.write_all(&frame).await.is_err() {
                                return true;
                            }
                        }
                        false
                    };
                    // The reading ends when the program does; the writing when the link is dropped,
                    // which closes its stdin and so ends it.
                    let in_use = tokio::select! {
                        () = read(&shared, BufReader::new(stdout)) => true,
                        in_use = writing => in_use,
                    };
                    if !in_use {
                        drop(stdin);
                        let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
                        return;
                    }
                }
                let _ = child.start_kill();
                let _ = child.wait().await;
                tracing::warn!("the network program stopped; starting it again");
            }
            Err(e) => tracing::warn!("{} did not start: {e}", program.display()),
        }
        let Some(shared) = shared.upgrade() else {
            return;
        };
        while from_app.try_recv().is_ok() {}
        {
            let mut state = shared.state.lock().unwrap();
            state.waiting.clear();
            for friend in &mut state.friends {
                friend.online = false;
            }
        }
        let _ = shared.events.send(LinkEvent::Friends);
        drop(shared);
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_millis(500);
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(30));
    }
}

async fn read(shared: &Weak<Shared>, mut from: impl tokio::io::AsyncRead + Unpin) {
    loop {
        let frame = match Frame::<Event>::read(&mut from).await {
            Ok(Some(frame)) => frame,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("the network program sent nonsense: {e}");
                return;
            }
        };
        let Some(shared) = shared.upgrade() else {
            return;
        };
        match frame {
            Frame::Message {
                peer, topic, data, ..
            } => {
                if !topic.starts_with(LINK_TOPICS) {
                    let data = data.into();
                    let _ = shared.events.send(LinkEvent::Message { peer, topic, data });
                }
            }
            Frame::Datagram { peer, data } => {
                let data = data.into();
                let _ = shared.events.send(LinkEvent::Datagram { peer, data });
            }
            Frame::Json(Event::Me { me }) => {
                let me = Me {
                    id: me.id,
                    name: me.name,
                    code: me.code,
                };
                shared.state.lock().unwrap().me = Some(me.clone());
                let _ = shared.events.send(LinkEvent::Me(me));
            }
            Frame::Json(Event::Friends { friends }) => {
                shared.state.lock().unwrap().friends = friends.into_iter().map(friend).collect();
                let _ = shared.events.send(LinkEvent::Friends);
            }
            Frame::Json(Event::Connected { peer }) => {
                let _ = shared.events.send(LinkEvent::Message {
                    peer,
                    topic: LINK_UP.to_owned(),
                    data: Bytes::new(),
                });
            }
            Frame::Json(Event::Done { id, error, picture }) => {
                let waiting = shared.state.lock().unwrap().waiting.remove(&id);
                if let Some(waiting) = waiting {
                    let _ = waiting.send(match error {
                        Some(error) => Err(error),
                        None => Ok(picture),
                    });
                }
            }
        }
    }
}

fn friend(f: proto::Friend) -> Friend {
    let state = match f.state {
        proto::FriendState::Friend => FriendState::Friend,
        proto::FriendState::Outgoing => FriendState::Outgoing,
        proto::FriendState::Incoming { request_id, note } => {
            FriendState::Incoming { request_id, note }
        }
    };
    Friend {
        id: f.id,
        name: f.name,
        online: f.online,
        state,
    }
}
