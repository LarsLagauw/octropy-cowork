use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use axum::body::{Body, to_bytes};
use axum::http::Request;
use cowork_core::{Ctx, Friend, Link, LinkEvent, Me, MemoryHub, Origin, SpaceKind, Store};
use futures_util::future::BoxFuture;
use loro::{ExportMode, LoroDoc};
use tokio::sync::broadcast;
use tower::ServiceExt;

use crate::spaces::{self, direct_id};
use crate::wire::{self, Item, Msg};

/// The test network: a [`MemoryHub`] where a computer can be taken off line.
#[derive(Clone, Default)]
struct Net {
    hub: MemoryHub,
    down: Arc<Mutex<HashSet<String>>>,
    taps: Arc<Mutex<Vec<broadcast::Sender<LinkEvent>>>>,
    sent: Arc<AtomicUsize>,
}

struct Switch {
    id: String,
    inner: Arc<dyn Link>,
    net: Net,
    events: broadcast::Sender<LinkEvent>,
}

impl Net {
    fn is_down(&self, a: &str, b: &str) -> bool {
        let down = self.down.lock().unwrap();
        down.contains(a) || down.contains(b)
    }

    fn set_down(&self, id: &str, value: bool) {
        {
            let mut down = self.down.lock().unwrap();
            if value {
                down.insert(id.to_owned());
            } else {
                down.remove(id);
            }
        }
        for tap in self.taps.lock().unwrap().iter() {
            let _ = tap.send(LinkEvent::Friends);
        }
    }
}

impl Link for Switch {
    fn me(&self) -> Option<Me> {
        self.inner.me()
    }

    fn friends(&self) -> Vec<Friend> {
        let mut friends = self.inner.friends();
        for f in &mut friends {
            f.online &= !self.net.is_down(&self.id, &f.id);
        }
        friends
    }

    fn events(&self) -> broadcast::Receiver<LinkEvent> {
        self.events.subscribe()
    }

    fn send(&self, peer: &str, topic: &str, data: Vec<u8>) -> BoxFuture<'static, Result<()>> {
        if self.net.is_down(&self.id, peer) {
            return Box::pin(async { Err(anyhow!("offline")) });
        }
        self.net.sent.fetch_add(1, Ordering::Relaxed);
        self.inner.send(peer, topic, data)
    }

    fn send_datagram(&self, peer: &str, data: &[u8]) -> Result<()> {
        self.inner.send_datagram(peer, data)
    }

    fn add_friend(&self, code: &str, note: &str) -> BoxFuture<'static, Result<()>> {
        self.inner.add_friend(code, note)
    }

    fn respond(&self, request_id: &str, accept: bool) -> BoxFuture<'static, Result<()>> {
        self.inner.respond(request_id, accept)
    }

    fn remove_friend(&self, id: &str) -> BoxFuture<'static, Result<()>> {
        self.inner.remove_friend(id)
    }

    fn set_profile(&self, name: &str, avatar: Option<Vec<u8>>) -> BoxFuture<'static, Result<()>> {
        self.inner.set_profile(name, avatar)
    }

    fn avatar(&self, id: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>>> {
        self.inner.avatar(id)
    }
}

struct Node {
    id: &'static str,
    ctx: Ctx,
}

impl Net {
    /// Once everything has arrived, nobody says anything more: no echo goes round.
    async fn quiet(&self) {
        settle().await;
        let before = self.sent.load(Ordering::Relaxed);
        settle().await;
        assert_eq!(before, self.sent.load(Ordering::Relaxed), "still talking");
    }
}

struct World {
    net: Net,
    dir: PathBuf,
}

impl World {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cowork-sync-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self {
            net: Net::default(),
            dir,
        }
    }

    fn node(&self, id: &'static str) -> Node {
        let inner: Arc<dyn Link> = self.net.hub.node(id, &format!("name-{id}"));
        let (events, _) = broadcast::channel(4096);
        self.net.taps.lock().unwrap().push(events.clone());
        let mut from = inner.events();
        let (net, to) = (self.net.clone(), events.clone());
        tokio::spawn(async move {
            while let Ok(event) = from.recv().await {
                let lost =
                    matches!(&event, LinkEvent::Message { peer, .. } if net.is_down(id, peer));
                if !lost {
                    let _ = to.send(event);
                }
            }
        });
        let link = Arc::new(Switch {
            id: id.to_owned(),
            inner,
            net: self.net.clone(),
            events,
        });
        let data_dir = self.dir.join(id);
        let store = Store::open(data_dir.join("store")).unwrap();
        let ctx = Ctx {
            store,
            link,
            data_dir,
        };
        crate::start(ctx.clone());
        Node { id, ctx }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn befriend(a: &Node, b: &Node) {
    a.ctx.link.add_friend(b.id, "hi").await.unwrap();
    b.ctx.link.respond(a.id, true).await.unwrap();
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..600 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never happened: {what}");
}

/// Long enough for anything on its way to have arrived.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

fn text(node: &Node, doc: &str) -> String {
    node.ctx
        .store
        .json(doc)
        .ok()
        .and_then(|v| v["t"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn append(node: &Node, doc: &str, words: &str) {
    node.ctx
        .store
        .write(doc, |d| {
            let t = d.get_text("t");
            Ok(t.insert(t.len_unicode(), words)?)
        })
        .unwrap();
}

fn members(node: &Node, space: &str) -> Vec<String> {
    node.ctx
        .store
        .space(space)
        .map(|s| s.members.into_keys().collect())
        .unwrap_or_default()
}

fn team(owner: &Node, others: &[&Node]) -> String {
    let mut all = vec![(owner.id.to_owned(), format!("name-{}", owner.id))];
    all.extend(
        others
            .iter()
            .map(|n| (n.id.to_owned(), format!("name-{}", n.id))),
    );
    spaces::create_team(&owner.ctx.store, "Team", &all).unwrap()
}

#[tokio::test]
async fn friends_get_a_conversation_and_offline_edits_converge() {
    let world = World::new("converge");
    let (a, b) = (world.node("a"), world.node("b"));
    befriend(&a, &b).await;
    let space = direct_id("a", "b");
    let chat = format!("{space}-chat");
    eventually("a conversation on both sides", || {
        members(&a, &space) == ["a", "b"] && members(&b, &space) == ["a", "b"]
    })
    .await;
    append(&a, &chat, "hello");
    eventually("b reads it", || text(&b, &chat) == "hello").await;

    world.net.set_down("b", true);
    append(&a, &chat, " from a");
    append(&b, &chat, " from b");
    a.ctx.store.create("note", &space, "document").unwrap();
    append(&a, "note", "written while apart");
    settle().await;
    assert!(!text(&b, &chat).contains("from a"));
    assert!(b.ctx.store.meta("note").is_none());

    world.net.set_down("b", false);
    eventually("both have everything", || {
        let merged = text(&a, &chat);
        merged.contains("from a")
            && merged.contains("from b")
            && merged == text(&b, &chat)
            && text(&b, "note") == "written while apart"
    })
    .await;

    b.ctx.store.delete("note", Origin::Local).unwrap();
    eventually("the deletion arrives", || {
        a.ctx
            .store
            .meta("note")
            .is_some_and(|m| m.deleted.is_some())
    })
    .await;
    world.net.quiet().await;
}

#[tokio::test]
async fn teams_reach_members_only_and_personal_stays_here() {
    let world = World::new("members");
    let (a, b, c) = (world.node("a"), world.node("b"), world.node("c"));
    a.ctx
        .store
        .create_space(
            "personal",
            "Me",
            SpaceKind::Personal,
            &[("a".into(), "A".into())],
        )
        .unwrap();
    a.ctx.store.create("diary", "personal", "document").unwrap();
    append(&a, "diary", "secret");
    befriend(&a, &b).await;
    befriend(&a, &c).await;
    let space = team(&a, &[&b]);
    a.ctx.store.create("plan", &space, "document").unwrap();
    append(&a, "plan", "the plan");
    eventually("b has the plan", || text(&b, "plan") == "the plan").await;
    settle().await;
    assert!(c.ctx.store.meta(&space).is_none() && c.ctx.store.meta("plan").is_none());
    for other in [&b, &c] {
        assert!(other.ctx.store.meta("personal").is_none());
        assert!(other.ctx.store.meta("diary").is_none());
    }

    // Invited later: everything comes, history included.
    spaces::invite(&a.ctx.store, &space, "a", "c", "name-c").unwrap();
    eventually("c has the plan", || text(&c, "plan") == "the plan").await;
    eventually("b learns of c", || members(&b, &space) == ["a", "b", "c"]).await;

    // b and c are not friends: what c writes reaches b through a.
    append(&c, "plan", ", and more");
    eventually("b has c's words", || {
        text(&b, "plan") == "the plan, and more"
    })
    .await;

    // Removed: told so, and nothing after it goes either way.
    spaces::remove_member(&a.ctx.store, &space, "a", "b").unwrap();
    eventually("b learns it was removed", || {
        members(&b, &space) == ["a", "c"]
    })
    .await;
    append(&a, "plan", " after");
    append(&b, "plan", " [b]");
    settle().await;
    assert!(!text(&b, "plan").contains("after"));
    assert!(!text(&a, "plan").contains("[b]"));
    assert!(!text(&c, "plan").contains("[b]"));

    // And back again.
    spaces::invite(&a.ctx.store, &space, "a", "b", "name-b").unwrap();
    eventually("b is back with everything", || {
        members(&b, &space) == ["a", "b", "c"]
            && text(&a, "plan") == text(&b, "plan")
            && text(&b, "plan") == text(&c, "plan")
            && text(&b, "plan").contains("after")
    })
    .await;

    // Leaving reaches the others, even from off line.
    world.net.set_down("c", true);
    spaces::remove_member(&c.ctx.store, &space, "c", "c").unwrap();
    settle().await;
    world.net.set_down("c", false);
    eventually("a and b see c left", || {
        members(&a, &space) == ["a", "b"] && members(&b, &space) == ["a", "b"]
    })
    .await;
    world.net.quiet().await;
}

#[tokio::test]
async fn files_arrive_in_pieces_and_only_for_members() {
    let world = World::new("files");
    let (a, b) = (world.node("a"), world.node("b"));
    befriend(&a, &b).await;
    let space = team(&a, &[&b]);
    let bytes: Vec<u8> = (0..3_500_000u32).map(|i| (i % 251) as u8).collect();
    let hash = a.ctx.store.put_blob(&bytes).unwrap();
    a.ctx.store.create("f", &space, "file").unwrap();
    a.ctx
        .store
        .write("f", |d| {
            let file = d.get_map("file");
            file.insert("hash", hash.as_str())?;
            file.insert("name", "data.bin")?;
            Ok(file.insert("size", bytes.len() as i64)?)
        })
        .unwrap();
    eventually("b has the bytes", || {
        b.ctx
            .store
            .blob(&hash)
            .unwrap()
            .is_some_and(|got| got == bytes)
    })
    .await;

    // A file no document of the space names is not handed out.
    let other = a.ctx.store.put_blob(b"private").unwrap();
    assert!(crate::blobs::read(&a.ctx.store, &space, &other, 0).is_none());
    assert!(crate::blobs::read(&a.ctx.store, &space, &hash, 0).is_some());
}

/// A message saying "here is a document", the way an ill-meaning friend could write it.
fn forged(space: &str, id: &str, kind: &str, doc: &LoroDoc) -> Vec<u8> {
    let data = doc.export(ExportMode::Snapshot).unwrap();
    let vv = doc.oplog_vv().encode();
    let meta = cowork_core::DocMeta {
        id: id.into(),
        space: space.into(),
        kind: kind.into(),
        created: 1,
        deleted: None,
    };
    let item = Item {
        meta,
        vv: vv.len(),
        data: data.len(),
    };
    let body = [vv, data].concat();
    wire::encode(&Msg::Docs { docs: vec![item] }, &body).unwrap()
}

fn space_doc(kind: &str, members: &[&str]) -> LoroDoc {
    let doc = LoroDoc::new();
    let map = doc.get_map("space");
    map.insert("name", "x").unwrap();
    map.insert("kind", kind).unwrap();
    for member in members {
        doc.get_map("members").insert(member, *member).unwrap();
    }
    doc.commit();
    doc
}

#[tokio::test]
async fn an_outsider_cannot_write_into_what_is_not_theirs() {
    let world = World::new("outsider");
    let (a, b, c) = (world.node("a"), world.node("b"), world.node("c"));
    befriend(&a, &b).await;
    befriend(&a, &c).await;
    let space = team(&a, &[&b]);
    a.ctx.store.create("plan", &space, "document").unwrap();
    append(&a, "plan", "mine");
    a.ctx
        .store
        .create_space(
            "personal",
            "Me",
            SpaceKind::Personal,
            &[("a".into(), "A".into())],
        )
        .unwrap();
    let dm = direct_id("a", "b");
    eventually("set up", || {
        text(&b, "plan") == "mine" && a.ctx.store.meta(&dm).is_some()
    })
    .await;
    settle().await;

    let words = LoroDoc::new();
    words.get_text("t").insert(0, "theirs").unwrap();
    words.commit();
    let attempts = [
        // Into a team they are not in.
        forged(&space, "plan", "document", &words),
        forged(&space, "intruder", "document", &words),
        // Adding themselves to it.
        forged(&space, &space, "space", &space_doc("team", &["a", "c"])),
        // Into the personal space, and a new space passing for it.
        forged("personal", "p1", "document", &words),
        forged(
            "personal",
            "personal",
            "space",
            &space_doc("team", &["a", "c"]),
        ),
        // Into the conversation of a and b.
        forged(&dm, &format!("{dm}-x"), "document", &words),
        // A space of their own that takes a's document.
        forged("evil", "evil", "space", &space_doc("team", &["a", "c"])),
        forged("evil", "plan", "document", &words),
        // A space that does not list a.
        forged("nothing", "nothing", "space", &space_doc("team", &["c"])),
    ];
    for message in attempts {
        c.ctx.link.send("a", wire::TOPIC, message).await.unwrap();
    }
    settle().await;
    assert_eq!(text(&a, "plan"), "mine");
    assert_eq!(members(&a, &space), ["a", "b"]);
    for id in ["intruder", "p1", "nothing", &format!("{dm}-x")] {
        assert!(a.ctx.store.meta(id).is_none(), "{id} was taken");
    }
    assert_eq!(
        a.ctx.store.space("personal").unwrap().kind,
        SpaceKind::Personal
    );
    // The space they made for the two of them is theirs to make.
    assert_eq!(members(&a, "evil"), ["a", "c"]);
}

#[tokio::test]
async fn the_routes_make_teams_of_friends() {
    let world = World::new("routes");
    let (a, b) = (world.node("a"), world.node("b"));
    befriend(&a, &b).await;
    let call = |method: &'static str, path: String, body: &'static str| {
        let router = crate::router(a.ctx.clone());
        async move {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            let response = router.oneshot(request).await.unwrap();
            let status = response.status().as_u16();
            let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
            (status, value)
        }
    };
    let (status, made) = call(
        "POST",
        "/cowork/spaces".into(),
        // The id the page's own parts use for a person is understood too.
        r#"{"name":"Us","members":["cowork|b@cowork.local"]}"#,
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let id = made["id"].as_str().unwrap().to_owned();
    eventually("b is in it", || members(&b, &id) == ["a", "b"]).await;
    let (status, _) = call(
        "POST",
        "/cowork/spaces".into(),
        r#"{"name":"Us","members":["z"]}"#,
    )
    .await;
    assert_eq!(status, 400);
    let (status, list) = call("GET", "/cowork/spaces".into(), "").await;
    assert_eq!(status, 200);
    assert_eq!(list["spaces"][0]["members"][1]["name"], "name-b");
    let (status, people) = call("GET", "/cowork/people".into(), "").await;
    assert_eq!(status, 200);
    assert_eq!(people["me"]["code"], "a");
    assert_eq!(people["friends"][0]["state"], "friend");
    let (status, _) = call(
        "PUT",
        "/cowork/profile".into(),
        r#"{"name":"Ann","picture":"iVBORw0KGgo="}"#,
    )
    .await;
    assert_eq!(status, 200);
    eventually("the new name is in the team", || {
        b.ctx
            .store
            .space(&id)
            .is_some_and(|s| s.members["a"] == "Ann")
    })
    .await;
    let (status, profile) = call("GET", "/cowork/profile".into(), "").await;
    assert_eq!((status, profile["hasPicture"].as_bool()), (200, Some(true)));
    let (status, _) = call("DELETE", format!("/cowork/spaces/{id}/members/b"), "").await;
    assert_eq!(status, 200);
    eventually("b is out", || members(&b, &id) == ["a"]).await;
}

#[tokio::test]
async fn a_document_moved_into_a_team_reaches_it() {
    let world = World::new("share");
    let (a, b) = (world.node("a"), world.node("b"));
    befriend(&a, &b).await;
    let space = team(&a, &[&b]);
    let hash = a.ctx.store.put_blob(b"attached").unwrap();
    a.ctx.store.create("draft", "personal", "document").unwrap();
    append(&a, "draft", "was private");
    a.ctx.store.create("scan", "personal", "file").unwrap();
    a.ctx
        .store
        .write("scan", |d| {
            Ok(d.get_map("file").insert("hash", hash.as_str())?)
        })
        .unwrap();
    eventually("the team is at b", || members(&b, &space) == ["a", "b"]).await;
    settle().await;
    assert!(b.ctx.store.meta("draft").is_none() && b.ctx.store.blob(&hash).unwrap().is_none());

    a.ctx.store.share("draft", &space).unwrap();
    a.ctx.store.share("scan", &space).unwrap();
    eventually("b has both", || {
        text(&b, "draft") == "was private" && b.ctx.store.blob(&hash).unwrap().is_some()
    })
    .await;
    append(&b, "draft", ", now ours");
    eventually("a has b's words", || {
        text(&a, "draft") == "was private, now ours"
    })
    .await;
}

#[tokio::test]
async fn an_invite_code_brings_in_a_stranger_and_the_team_meets() {
    use crate::teams::{self, Role};
    let world = World::new("invite");
    let (a, b, c) = (world.node("aaaa"), world.node("bbbb"), world.node("cccc"));
    let me = |n: &Node| n.ctx.link.me().unwrap();
    let knows = |n: &Node, id: &str| {
        n.ctx
            .link
            .friends()
            .iter()
            .any(|f| f.id == id && f.state == cowork_core::FriendState::Friend)
    };

    let id = teams::create(&a.ctx.store, &me(&a), "Street").unwrap();
    assert!(teams::create(&a.ctx.store, &me(&a), "Second").is_err());
    let code = teams::new_invite_code(&a.ctx.store, &id, &me(&a)).unwrap();

    // Nobody knows anybody: the code alone brings B and C in.
    for newcomer in [&b, &c] {
        let (invite, already) = teams::join(&newcomer.ctx, &format!(" {code}\n")).unwrap();
        assert_eq!((invite.name.as_str(), already), ("Street", false));
        eventually("the newcomer has the team", || {
            members(newcomer, &id).contains(&newcomer.id.to_owned())
        })
        .await;
        eventually("the invitation is cleared", || teams::pending(&newcomer.ctx.store).is_empty()).await;
    }
    assert_eq!(members(&a, &id), ["aaaa", "bbbb", "cccc"]);

    // B and C were never introduced, and find each other through the team.
    eventually("the two newcomers know each other", || knows(&b, c.id) && knows(&c, b.id)).await;
    // What a later move to signed permissions needs to know: who owned it, and who it introduced.
    assert_eq!(teams::noted(&c.ctx.store, "owners", &id).as_deref(), Some(a.id));
    assert_eq!(teams::noted(&c.ctx.store, "friends", a.id).as_deref(), Some(id.as_str()));

    // A member cannot manage; the owner can, and an admin can.
    assert!(teams::stop_invites(&b.ctx.store, &id, b.id).is_err());
    assert!(teams::remove(&b.ctx.store, &id, b.id, c.id).is_err());
    teams::set_role(&a.ctx.store, &id, a.id, b.id, true).unwrap();
    let role_on_b = || teams::role(&b.ctx.store, &b.ctx.store.space(&id).unwrap(), b.id);
    eventually("B hears it is an admin", || role_on_b() == Role::Admin).await;

    // Removing somebody ends the code they know.
    teams::remove(&a.ctx.store, &id, a.id, c.id).unwrap();
    eventually("C hears it is out", || teams::current(&c.ctx.store, c.id).is_none()).await;
    teams::join(&c.ctx, &code).unwrap();
    settle().await;
    settle().await;
    assert_eq!(members(&a, &id), ["aaaa", "bbbb"]);

    // The owner leaving hands the team to an admin.
    teams::remove(&a.ctx.store, &id, a.id, a.id).unwrap();
    eventually("B owns the team", || {
        let space = b.ctx.store.space(&id).unwrap();
        space.members.len() == 1 && teams::owner(&b.ctx.store, &space) == b.id
    })
    .await;
}

#[test]
fn an_invite_code_reads_back() {
    use crate::teams::Invite;
    let invite = Invite {
        secret: "s".into(),
        team: "t".into(),
        inviter: "i".into(),
        name: "Noor's street. 14 June".into(),
        code: "SYN1-ab.cd_ef".into(),
    };
    assert_eq!(Invite::decode(&invite.encode()), Some(invite));
    assert_eq!(Invite::decode("SYN1-abc"), None);
}
