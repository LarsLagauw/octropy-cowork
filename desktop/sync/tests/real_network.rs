//! Computers through the real network program, all on this one. Needs `COWORK_BRIDGE` (the
//! program), `COWORK_TEST_NODES`, a short path prefix: `<prefix>a`, `b` and `c` become the network
//! data folders and `<prefix>app-a`, `b` and `c` the app's; and `COWORK_TEST_LINKER`, a program
//! that makes the computer of one folder a second computer of the person in another. Run with
//! `--ignored --nocapture`.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cowork_core::{Ctx, FriendState, Link, LinkEvent, Store};
use cowork_link::BridgeLink;
use tokio::sync::broadcast::Receiver;

struct Computer {
    ctx: Ctx,
    nodes: String,
    letter: &'static str,
}

impl Computer {
    fn new(letter: &'static str) -> Self {
        let var = |name| std::env::var_os(name).expect(name).into_string().unwrap();
        let program = PathBuf::from(var("COWORK_BRIDGE"));
        let nodes = var("COWORK_TEST_NODES");
        let link = BridgeLink::with_program(
            program,
            vec![("COWORK_OCTROPY_DATA".into(), format!("{nodes}{letter}"))],
        );
        let data_dir = PathBuf::from(format!("{nodes}app-{letter}"));
        let _ = std::fs::remove_dir_all(&data_dir);
        let ctx = Ctx {
            store: Store::open(data_dir.join("store")).unwrap(),
            link,
            data_dir,
        };
        Self { ctx, nodes, letter }
    }

    fn link(&self) -> &Arc<dyn Link> {
        &self.ctx.link
    }

    fn id(&self) -> String {
        self.link().me().unwrap().id
    }

    fn sees(&self, other: &str, online: bool) -> bool {
        self.link()
            .friends()
            .iter()
            .any(|f| f.id == other && f.state == FriendState::Friend && f.online == online)
    }

    /// The process of this computer's network program: a child of this test with its folder.
    fn program_pid(&self) -> String {
        let children = Command::new("pgrep")
            .args(["-P", &std::process::id().to_string()])
            .output()
            .unwrap();
        let wanted = format!("COWORK_OCTROPY_DATA={}{}", self.nodes, self.letter);
        String::from_utf8_lossy(&children.stdout)
            .split_whitespace()
            .find(|pid| {
                let ps = Command::new("ps")
                    .args(["eww", "-o", "command=", "-p", pid])
                    .output()
                    .unwrap();
                String::from_utf8_lossy(&ps.stdout)
                    .split_whitespace()
                    .any(|w| w == wanted)
            })
            .expect("the network program")
            .to_owned()
    }

    fn signal(&self, signal: &str, pid: &str) {
        let status = Command::new("kill").args([signal, pid]).status().unwrap();
        assert!(status.success());
    }

    fn text(&self, doc: &str) -> String {
        self.ctx
            .store
            .json(doc)
            .ok()
            .and_then(|v| v["t"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn append(&self, doc: &str, words: &str) {
        self.ctx
            .store
            .write(doc, |d| {
                let t = d.get_text("t");
                Ok(t.insert(t.len_unicode(), words)?)
            })
            .unwrap();
    }
}

async fn eventually(what: &str, within: u64, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(
            start.elapsed() < Duration::from_secs(within),
            "never happened: {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!("{what}: {:.2} s", start.elapsed().as_secs_f32());
}

/// The next message of a topic, which must be from `from`.
async fn message(
    events: &mut Receiver<LinkEvent>,
    from: &str,
    topic: &str,
    within: u64,
) -> Vec<u8> {
    let wait = async {
        loop {
            match events.recv().await.unwrap() {
                LinkEvent::Message {
                    peer,
                    topic: t,
                    data,
                } if t == topic => {
                    assert_eq!(peer, from, "who sent {topic}");
                    return data.to_vec();
                }
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(within), wait)
        .await
        .unwrap_or_else(|_| panic!("no {topic} message"))
}

/// Sends datagrams until one arrives, then two bursts, and says how many of the second arrived.
async fn datagrams(from: &Computer, to: &Computer) -> usize {
    let mut events = to.link().events();
    let (peer, sender) = (to.id(), from.id());
    let start = Instant::now();
    let first = async {
        loop {
            from.link().send_datagram(&peer, b"first").unwrap();
            let heard = tokio::time::timeout(Duration::from_millis(100), async {
                loop {
                    if let Ok(LinkEvent::Datagram { .. }) = events.recv().await {
                        break;
                    }
                }
            });
            if heard.await.is_ok() {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), first)
        .await
        .expect("no datagram arrived");
    println!(
        "first datagram after {:.2} s",
        start.elapsed().as_secs_f32()
    );
    let packet = [7u8; 1200];
    let mut got = 0;
    // A connection just opened drops some while it finds its speed; the second burst counts.
    for burst in ["first", "second"] {
        let send = async {
            for _ in 0..500 {
                from.link().send_datagram(&peer, &packet).unwrap();
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        let receive = async {
            let mut got = 0;
            while let Ok(Ok(event)) =
                tokio::time::timeout(Duration::from_millis(1500), events.recv()).await
            {
                if matches!(event, LinkEvent::Datagram { peer, data } if peer == sender && data.len() == 1200)
                {
                    got += 1;
                }
            }
            got
        };
        got = tokio::join!(send, receive).1;
        println!("{burst} burst: {got} of 500");
    }
    got
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the network program"]
async fn two_computers_over_the_real_network() {
    let a = Computer::new("a");
    let b = Computer::new("b");
    eventually("both have an identity", 120, || {
        a.link().me().is_some() && b.link().me().is_some()
    })
    .await;
    let (ida, idb) = (a.id(), b.id());
    a.link().set_profile("Alice (test)", None).await.unwrap();
    b.link().set_profile("Bob (test)", None).await.unwrap();
    eventually("names are set", 20, || {
        a.link().me().unwrap().name == "Alice (test)" && b.link().me().unwrap().name == "Bob (test)"
    })
    .await;
    let code = b.link().me().unwrap().code;
    assert!(code.starts_with("SYN1-"), "{code}");
    assert!(a.link().add_friend("nonsense", "").await.is_err());
    assert!(
        a.link()
            .add_friend(&a.link().me().unwrap().code, "")
            .await
            .is_err()
    );

    a.link()
        .add_friend(&code, "hi from the test")
        .await
        .unwrap();
    eventually("the request arrives", 90, || {
        b.link().friends().iter().any(|f| {
            f.id == ida && matches!(&f.state, FriendState::Incoming { note, .. } if note == "hi from the test")
        })
    })
    .await;
    // Nobody but a friend gets through: a has asked, b has not said yes.
    assert!(
        a.link()
            .send(&idb, "test", b"too early".to_vec())
            .await
            .is_err()
    );
    let request = b
        .link()
        .friends()
        .into_iter()
        .find_map(|f| match f.state {
            FriendState::Incoming { request_id, .. } => Some(request_id),
            _ => None,
        })
        .unwrap();
    b.link().respond(&request, true).await.unwrap();
    eventually("friends and online on both sides", 90, || {
        a.sees(&idb, true) && b.sees(&ida, true)
    })
    .await;

    let mut at_b = b.link().events();
    let mut at_a = a.link().events();
    a.link().send(&idb, "test", b"ping".to_vec()).await.unwrap();
    assert_eq!(message(&mut at_b, &ida, "test", 20).await, b"ping");
    b.link().send(&ida, "test", b"pong".to_vec()).await.unwrap();
    assert_eq!(message(&mut at_a, &idb, "test", 20).await, b"pong");
    let large: Vec<u8> = (0..7_000_000u32).map(|i| (i % 253) as u8).collect();
    let start = Instant::now();
    a.link().send(&idb, "large", large.clone()).await.unwrap();
    assert_eq!(message(&mut at_b, &ida, "large", 60).await, large);
    println!("7 MB message: {:.2} s", start.elapsed().as_secs_f32());
    for i in 0..200u32 {
        // Not awaited: sent in the order of the calls all the same.
        drop(a.link().send(&idb, "order", i.to_be_bytes().to_vec()));
    }
    for i in 0..200u32 {
        assert_eq!(message(&mut at_b, &ida, "order", 20).await, i.to_be_bytes());
    }

    assert!(datagrams(&a, &b).await > 450, "datagrams from a to b");
    assert!(datagrams(&b, &a).await > 450, "datagrams from b to a");

    let mut picture = b"\x89PNG\r\n\x1a\n".to_vec();
    picture.extend((0..100_000u32).map(|i| (i * 7 % 256) as u8));
    a.link()
        .set_profile("Alice (test)", Some(picture.clone()))
        .await
        .unwrap();
    assert_eq!(
        a.link().avatar(&ida).await.unwrap().as_deref(),
        Some(&picture[..])
    );
    let start = Instant::now();
    while b.link().avatar(&ida).await.unwrap().as_deref() != Some(&picture[..]) {
        assert!(start.elapsed() < Duration::from_secs(30), "no picture");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!(
        "picture at the friend: {:.2} s",
        start.elapsed().as_secs_f32()
    );

    // Replication over the two real links.
    cowork_sync::start(a.ctx.clone());
    cowork_sync::start(b.ctx.clone());
    let dm = cowork_sync::direct_id(&ida, &idb);
    let chat = format!("{dm}-chat");
    eventually("a conversation on both", 30, || {
        a.ctx.store.space(&dm).is_some() && b.ctx.store.space(&dm).is_some()
    })
    .await;
    a.append(&chat, "hello");
    eventually("b reads it", 20, || b.text(&chat) == "hello").await;
    let team = cowork_sync::spaces::create_team(
        &a.ctx.store,
        "Test team",
        &[
            (ida.clone(), "Alice (test)".into()),
            (idb.clone(), "Bob (test)".into()),
        ],
    )
    .unwrap();
    a.ctx.store.create("plan", &team, "document").unwrap();
    a.append("plan", "the plan");
    let file: Vec<u8> = (0..5_000_000u32).map(|i| (i % 241) as u8).collect();
    let hash = a.ctx.store.put_blob(&file).unwrap();
    a.ctx.store.create("f", &team, "file").unwrap();
    a.ctx
        .store
        .write("f", |d| {
            let map = d.get_map("file");
            map.insert("hash", hash.as_str())?;
            map.insert("name", "test.bin")?;
            Ok(map.insert("size", file.len() as i64)?)
        })
        .unwrap();
    eventually("the team document at b", 30, || {
        b.text("plan") == "the plan"
    })
    .await;
    eventually("the 5 MB file at b", 60, || {
        b.ctx
            .store
            .blob(&hash)
            .unwrap()
            .is_some_and(|got| got == file)
    })
    .await;
    b.append("plan", ", agreed");
    eventually("b's words at a", 20, || {
        a.text("plan") == "the plan, agreed"
    })
    .await;

    // The network program dies: it is started again and what was written meanwhile arrives.
    let pid = b.program_pid();
    b.signal("-KILL", &pid);
    a.append("plan", " [written while b was down]");
    b.append(&chat, " [b wrote this while down]");
    eventually("a sees b go", 45, || a.sees(&idb, false)).await;
    eventually("b is back", 90, || a.sees(&idb, true) && b.sees(&ida, true)).await;
    eventually("both converge after the restart", 45, || {
        a.text("plan") == b.text("plan")
            && b.text("plan").contains("while b was down")
            && a.text(&chat) == b.text(&chat)
            && a.text(&chat).contains("while down")
    })
    .await;

    // The computer stops answering (asleep): online must not stay on.
    let pid = b.program_pid();
    b.signal("-STOP", &pid);
    eventually("a sees a silent b as offline", 60, || a.sees(&idb, false)).await;
    a.append("plan", " [written while b slept]");
    b.signal("-CONT", &pid);
    eventually("b wakes and is online again", 90, || {
        a.sees(&idb, true) && b.sees(&ida, true)
    })
    .await;
    eventually("b has what was written while it slept", 45, || {
        b.text("plan").contains("while b slept")
    })
    .await;

    // A second computer of Bob's, linked to his account, is Bob too.
    let linked = Command::new(std::env::var_os("COWORK_TEST_LINKER").expect("COWORK_TEST_LINKER"))
        .args([format!("{}b", b.nodes), format!("{}c", b.nodes)])
        .status()
        .unwrap();
    assert!(linked.success(), "linking the second computer");
    let c = Computer::new("c");
    eventually("Bob's second computer is Bob", 120, || {
        c.link().me().is_some_and(|me| me.id == idb)
    })
    .await;
    cowork_sync::start(c.ctx.clone());
    // It adds Alice as anybody would, and she lets it in by herself: she knows the person.
    let alice = a.link().me().unwrap().code;
    c.link().add_friend(&alice, "").await.unwrap();
    eventually("Alice lets it in by herself", 90, || c.sees(&ida, true)).await;
    assert_eq!(a.link().friends().len(), 1, "one entry for one person");
    eventually("the second computer gets the team", 45, || {
        c.text("plan") == a.text("plan") && c.text(&chat) == a.text(&chat)
    })
    .await;
    let (mut at_a, mut at_b, mut at_c) = (a.link().events(), b.link().events(), c.link().events());
    a.link()
        .send(&idb, "both", b"to Bob".to_vec())
        .await
        .unwrap();
    assert_eq!(message(&mut at_b, &ida, "both", 20).await, b"to Bob");
    assert_eq!(message(&mut at_c, &ida, "both", 20).await, b"to Bob");
    c.link()
        .send(&ida, "desk", b"from his desk".to_vec())
        .await
        .unwrap();
    assert_eq!(message(&mut at_a, &idb, "desk", 20).await, b"from his desk");
    assert!(
        datagrams(&a, &c).await > 450,
        "call packets go to the computer last heard from"
    );
    assert!(datagrams(&c, &a).await > 450, "datagrams from c to a");

    // Removing a friend ends it, both ways, on every computer of theirs.
    a.link().remove_friend(&idb).await.unwrap();
    eventually("a has no b, b and c see a offline", 30, || {
        a.link().friends().iter().all(|f| f.id != idb) && b.sees(&ida, false) && c.sees(&ida, false)
    })
    .await;
    a.append("plan", " [after goodbye]");
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(
        b.sees(&ida, false) && c.sees(&ida, false),
        "a stranger got back in"
    );
    assert!(!b.text("plan").contains("goodbye"));
}
