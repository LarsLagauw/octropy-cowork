# Octropy Cowork

One workspace for a small group, running on your own computers: documents you write together, messages
and direct messages, tasks, databases, files, canvas boards and calls. No accounts and no company server: the
computers talk to each other directly. Your own AI agent can work in it through MCP; the app itself has
no AI.

Early version. **macOS on Apple silicon only.**

## Get it

Download `Octropy-Cowork.dmg` from the
[latest release](https://github.com/LarsLagauw/octropy-cowork/releases/latest), drag the app to
Applications and open it. It is not notarised by Apple, so the first time: try to open it, then go to
System Settings › Privacy & Security and choose **Open Anyway**.

To talk to somebody, open **Settings › Profile & friends**, send them your friend code, and add theirs.

For a team, open **Settings › Team**: create one and send its invite code; others paste it in the same
place. Roles (owner, admin, member) are honoured by the app, not yet enforced by signatures: a member
running a changed copy could ignore them.

## What is in this repository

The app: the web interface (`apps/web`, `packages`, the engines in `crates`) and the program around it
(`desktop`, Rust). It is a modified version of an AGPL-3.0 workspace application; [NOTICE.md](NOTICE.md)
says which one and what changed.

Reaching other people is done by [Octropy](https://octropy.net), a separate program that is **not** open
source and is not in this repository. The app talks to it through a small program of its own, over the
protocol in [`desktop/link-proto`](desktop/link-proto/src/lib.rs). The release DMG includes both; without
them the app builds and works on one computer.

## Build it

You need Rust, Node, and a recent macOS on Apple silicon.

```bash
desktop/build-web.sh
desktop/package.sh
```

`desktop/package.sh` writes `dist/Octropy Cowork.app` and its DMG. Set `COWORK_BRIDGE_BIN` and
`COWORK_NODE_APP` to include the two network programs.

For work on the app without the network:

```bash
cd desktop && COWORK_NO_LINK=1 cargo run -p cowork -- --headless
```

## Licence

AGPL-3.0, see [LICENSE.txt](LICENSE.txt). The crate `desktop/link-proto` is MIT OR Apache-2.0.
