#!/usr/bin/env python3
"""The call test: three pretend computers, each with a headless WKWebView.

    python3 -I desktop/calls/e2e/run.py

Silent, no window, no camera or microphone. Builds into a temporary folder.
"""
import json, pathlib, queue, shutil, subprocess, sys, tempfile, threading, time

COWORK = pathlib.Path(__file__).resolve().parents[3]
HERE = COWORK / "desktop/calls/e2e"
BUN = COWORK / ".tools/node_modules/.bin/bun"
ALICE, BOB, CAROL = 0, 1, 2
NAMES = ["alice", "bob", "carol"]


def user(name):
    """The id the app's page knows a person by."""
    return f"cowork|{name}@cowork.local"
failed = []


def check(label, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + label + (f"   {detail}" if detail else ""), flush=True)
    if not ok:
        failed.append(label)


class Views:
    def __init__(self, binary):
        self.p = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.answers = queue.Queue()
        threading.Thread(target=lambda: [self.answers.put(line) for line in self.p.stdout], daemon=True).start()

    def command(self, **c):
        self.p.stdin.write(json.dumps(c) + "\n")
        self.p.stdin.flush()
        try:
            return json.loads(self.answers.get(timeout=30))
        except queue.Empty:
            raise RuntimeError(f"no answer to {c}") from None

    def js(self, view, code):
        answer = self.command(view=view, js=code)
        if "error" in answer:
            raise RuntimeError(f"{NAMES[view]}: {answer['error']}\n  {code}")
        return answer.get("ok")

    def open(self, view):
        self.command(view=view, open=f"http://127.0.0.1:{47801 + view}/test/index.html?{time.time()}")
        deadline = time.time() + 20
        while True:
            time.sleep(0.5)
            if self.js(view, "return !!window.call && performance.now() < 5000"):
                break
            if time.time() > deadline:
                raise RuntimeError("page did not load")
        return self.js(view, "return await call.ready()")

    def until(self, view, code, good, seconds=20):
        deadline = time.time() + seconds
        while True:
            value = self.js(view, code)
            if good(value) or time.time() > deadline:
                return value
            time.sleep(0.5)


def sees(colour, hz):
    """Both a moving picture of this colour and this tone arrive."""
    def good(person):
        mic, cam = person.get("microphone", {}), person.get("camera", {})
        return (abs(mic.get("hz", 0) - hz) < 30 and cam.get("picture", "").startswith(colour)
                and (cam.get("frames") or 0) > 10 and not mic.get("muted") and not cam.get("muted"))
    return good


def media(views, view, other, colour, hz, label, seconds=25):
    got = views.until(view, "return await call.remote()",
                      lambda r: sees(colour, hz)(r.get(user(other), {})), seconds)
    person = got.get(user(other), {})
    check(label, sees(colour, hz)(person), json.dumps(person))
    if not sees(colour, hz)(person):
        for who in (view, NAMES.index(other)):
            print(f"      {NAMES[who]}'s page said:", views.js(who, "return call.events.slice(-12)"))
            print(f"      {NAMES[who]}'s signals:", views.js(who, "return call.frames.filter(f => f.type === 'signal')"
                  ".slice(-12).map(f => f.data.data.kind + ' ' + (f.data.data.epoch || '').slice(0, 4))"))
    return person


def scenario(v):
    for who in (ALICE, BOB, CAROL):
        check(f"{NAMES[who]} page ready", v.open(who) == "running")

    print("-- a call in a direct conversation")
    t0 = time.time()
    token = v.js(ALICE, "return await call.start('dm-alice-bob-chat')")
    v.js(ALICE, "await call.publish('rgb(255,0,0)', 440)")
    ring = v.until(BOB, "return call.frames.filter(f => f.type === 'call_started')", bool, 10)
    check("bob is rung", bool(ring) and ring[0]["data"]["channel_id"] == "dm-alice-bob-chat",
          f"after {time.time() - t0:.1f}s")
    check("carol, not in the conversation, is not rung",
          not v.js(CAROL, "return call.frames.some(f => f.type === 'call_started')"))
    call_id = ring[0]["data"]["call_id"]
    t0 = time.time()
    v.js(BOB, f"await call.join('{call_id}')")
    v.js(BOB, "await call.publish('rgb(0,0,255)', 880)")
    media(v, BOB, "alice", "red", 440, "bob sees and hears alice")
    print(f"      (first picture and sound {time.time() - t0:.1f}s after joining)")
    person = media(v, ALICE, "bob", "blue", 880, "alice sees and hears bob")
    print("      codecs:", person.get("microphone", {}).get("codec"), person.get("camera", {}).get("codec"),
          person.get("camera", {}).get("picture"))
    time.sleep(5)
    def measure():
        return (v.js(ALICE, "return await call.remote()")[user("bob")]["camera"], v.js(BOB, "return call.drawn()"))
    first, drew = measure()
    time.sleep(4)
    after, drew_after = measure()
    fps, drawn = (after["frames"] - first["frames"]) / 4, (drew_after - drew) / 4
    # The rate itself depends on how often a hidden page on a busy computer captures its canvas
    # (a plain connection inside one page stutters the same way), so only a collapse or a lost
    # packet counts.
    check("pictures keep coming, none lost", fps > drawn / 2 and after["lost"] == 0,
          f"{fps:.0f} fps of {drawn:.0f} drawn, {after['picture']}, lost {after['lost']}")

    print("-- switching things off and on")
    v.js(BOB, "await call.mic(false); await call.camera(false)")
    got = v.until(ALICE, f"return (await call.remote())['{user('bob')}']",
                  lambda p: p["microphone"]["muted"] and p["camera"]["muted"], 8)
    check("alice sees bob muted and his camera off", got["microphone"]["muted"] and got["camera"]["muted"])
    frames = v.js(ALICE, "return await call.remote()")[user("bob")]["camera"]["frames"]
    v.js(BOB, "await call.mic(true); await call.camera(true)")
    person = media(v, ALICE, "bob", "blue", 880, "and back on", 10)
    got = v.until(ALICE, f"return (await call.remote())['{user('bob')}'].camera.frames",
                  lambda n: n > frames + 20, 8)
    check("new pictures arrive after the camera is on again", got > frames + 20, f"{got - frames} more")

    v.js(ALICE, "await call.share(true)")
    got = v.until(BOB, f"return (await call.remote())['{user('alice')}'].screen_share || {{}}",
                  lambda p: p.get("picture", "").startswith("yellow") and (p.get("frames") or 0) > 10, 15)
    check("bob sees alice's shared screen", got.get("picture", "").startswith("yellow"),
          f"{got.get('picture')} {got.get('codec')}")
    got = v.until(BOB, f"return (await call.remote())['{user('alice')}'].screen_share || {{}}",
                  lambda p: p.get("picture") == "yellow 1920x1080", 20)
    check("the share reaches its full size", got.get("picture") == "yellow 1920x1080", got.get("picture"))
    got = v.until(BOB, f"return (await call.remote())['{user('alice')}'].screen_share_audio || {{}}",
                  lambda p: abs(p.get("hz", 0) - 1200) < 30, 8)
    check("and hears its sound", abs(got.get("hz", 0) - 1200) < 30, f"{got.get('hz')} Hz")
    v.js(ALICE, "await call.share(false)")
    got = v.until(BOB, f"return (await call.remote())['{user('alice')}']", lambda p: "screen_share" not in p, 8)
    check("and it goes away again", "screen_share" not in got)

    v.js(ALICE, "await call.say('hello')")
    got = v.until(BOB, "return call.events.filter(e => e.startsWith('data '))", bool, 8)
    check("a reaction/presence message arrives", got[-1:] == ["data test hello"], str(got))

    print("-- a page reloaded in the middle of the call")
    for who, other, colour, hz in ((BOB, ALICE, "blue", 880), (ALICE, BOB, "red", 440)):
        colour_css = "rgb(0,0,255)" if who == BOB else "rgb(255,0,0)"
        v.open(who)
        v.js(who, "await call.start('dm-alice-bob-chat')")
        v.js(who, f"await call.publish('{colour_css}', {hz})")
        t0 = time.time()
        media(v, other, NAMES[who], colour, hz,
              f"{NAMES[who]} reloads ({'answerer' if who == BOB else 'offerer'}): media comes back", 40)
        back = ("blue", 880) if other == BOB else ("red", 440)
        media(v, who, NAMES[other], back[0], back[1], f"  and {NAMES[who]} gets {NAMES[other]} again", 40)
        print(f"      ({time.time() - t0:.1f}s)")

    print("-- hanging up")
    record = v.js(ALICE, "return (await call.active()).calls[0].callId")
    v.js(BOB, "await call.leave()")
    got = v.until(ALICE, "return Object.keys(await call.remote())", lambda k: not k, 8)
    check("alice sees bob gone", got == [])
    listed = v.js(BOB, "return await call.active()")["calls"]
    check("the call goes on for alice", len(listed) == 1 and listed[0]["participantCount"] == 1, str(listed))
    v.js(ALICE, "await call.leave()")
    got = v.until(BOB, "return await call.active()", lambda a: not a["calls"], 8)
    check("and ends when she leaves", got["calls"] == [])
    check("bob is told it ended", v.js(BOB, "return call.frames.some(f => f.type === 'call_ended')"))
    saved = v.js(ALICE, f"return await call.record('{record}')")
    check("it is in alice's history", saved["isActive"] is False and len(saved["participants"]) == 2,
          f"{saved['durationMs']} ms")

    print("-- declining")
    v.js(ALICE, "await call.start('dm-alice-bob-chat'); await call.publish('rgb(255,0,0)', 440)")
    active = v.until(BOB, "return (await call.active()).calls", bool, 8)
    v.js(BOB, f"await call.decline('{active[0]['callId']}')")
    got = v.until(ALICE, "return call.frames.filter(f => f.type === 'call_peer_declined')", bool, 8)
    check("alice hears that bob declined", bool(got) and got[0]["data"]["name"] == "Bob")
    check("bob's ring is stopped", v.js(BOB, "return call.frames.some(f => f.type === 'call_declined')"))
    v.js(ALICE, "await call.leave()")
    v.until(BOB, "return await call.active()", lambda a: not a["calls"], 8)

    print("-- three people in a team channel")
    for who, colour, hz in ((ALICE, "rgb(255,0,0)", 440), (BOB, "rgb(0,0,255)", 880),
                            (CAROL, "rgb(0,160,0)", 660)):
        v.open(who)
        v.js(who, "await call.start('team-chat')")
        v.js(who, f"await call.publish('{colour}', {hz})")
    looks = {"alice": ("red", 440), "bob": ("blue", 880), "carol": ("green", 660)}
    for who in (ALICE, BOB, CAROL):
        for other, (colour, hz) in looks.items():
            if other != NAMES[who]:
                media(v, who, other, colour, hz, f"{NAMES[who]} sees and hears {other}")

    print("-- one page disappears without hanging up (crash, closed window)")
    v.command(view=CAROL, open="about:blank")
    t0 = time.time()
    got = v.until(ALICE, "return Object.keys(await call.remote())", lambda k: k == [user("bob")], 40)
    check("carol is dropped from the call", got == [user("bob")], f"after {time.time() - t0:.0f}s")
    media(v, ALICE, "bob", "blue", 880, "the other two carry on", 10)
    v.js(ALICE, "await call.leave()")
    v.js(BOB, "await call.leave()")


def main():
    work = pathlib.Path(tempfile.mkdtemp(prefix="cw-calls-"))
    server = views = None
    try:
        subprocess.run(["cargo", "build", "-q", "-p", "cowork-calls", "--example", "two_computers"],
                       cwd=COWORK / "desktop", check=True)
        subprocess.run([BUN, "build", HERE / "harness.ts", "--outdir", work / "pages"], check=True,
                       stdout=subprocess.DEVNULL, cwd=COWORK / "apps/web")
        shutil.copy(HERE / "index.html", work / "pages")
        subprocess.run(["swiftc", "-O", HERE / "driver.swift", "-o", work / "driver"], check=True)
        server = subprocess.Popen(
            [COWORK / "desktop/target/debug/examples/two_computers", work / "pages", work / "data"],
            stdout=subprocess.PIPE, text=True)
        for _ in range(3):
            print(server.stdout.readline().strip())
        views = Views(work / "driver")
        scenario(views)
    finally:
        # Only what was started here.
        for process in (views and views.p, server):
            if process:
                process.terminate()
                process.wait()
        shutil.rmtree(work, ignore_errors=True)
    print(f"{len(failed)} failed" if failed else "all passed")
    sys.exit(bool(failed))


main()
