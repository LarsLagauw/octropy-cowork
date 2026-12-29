//! Who is using the app, and the people they know: what upstream's authentication service would
//! answer. Nobody logs in; the identity is this computer's on Octropy.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::routing::{get, post};
use axum::Router;
use cowork_core::store::SPACE_KIND;
use cowork_core::{FriendState, SpaceInfo, SpaceKind, peer_of, user_id};
use serde_json::{Value, json};

use crate::data::{Data, time};
use crate::{Answer, Shared, body, ok};

/// The team the page shows: the first shared space that is a team, not a group made for one
/// channel. Upstream has one team per account.
pub fn team_space(data: &Data) -> Option<SpaceInfo> {
    let mut teams: Vec<_> = data
        .shared_spaces()
        .into_iter()
        .filter(|s| s.kind == SpaceKind::Team)
        .filter(|s| {
            !data
                .store
                .read(&s.id, |doc| doc.get_map("space").get("group").is_some())
                .unwrap_or(false)
        })
        .collect();
    teams.sort_by_key(|s| data.store.meta(&s.id).map(|m| m.created));
    teams.into_iter().next()
}

/// Peer id and name of this person and everyone they know.
pub fn people(data: &Data) -> Vec<(String, String)> {
    let mut all = BTreeMap::new();
    for space in data.store.of_kind(SPACE_KIND).iter().filter_map(|m| data.store.space(&m.id)) {
        all.extend(space.members);
    }
    for friend in data.ctx.link.friends() {
        if friend.state == FriendState::Friend {
            all.insert(friend.id, friend.name);
        }
    }
    let (me, name) = data.me();
    all.insert(me, name);
    all.into_iter().collect()
}

fn email(peer: &str) -> String {
    format!("{peer}@cowork.local")
}

/// A display name split the way upstream keeps names.
fn name_parts(name: &str) -> (String, String) {
    let (first, last) = name.trim().split_once(' ').unwrap_or((name.trim(), ""));
    (first.to_owned(), last.to_owned())
}

fn identity(data: &Data) -> Value {
    let (me, name) = data.me();
    json!({
        "userId": user_id(&me),
        "email": email(&me),
        "name": name,
        "permissions": [],
        "licenseStatus": "Active",
        "tutorialComplete": true,
        "hasChromeExt": false,
        "hasTrialed": true,
        "aiDataConsent": false,
        "referralCode": "",
        "createdAt": time(data.store.meta("personal").map_or(0, |m| m.created)),
    })
}

fn names(data: &Data, ids: &Value) -> Value {
    let names: Vec<Value> = ids
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|id| {
            let (first, last) = name_parts(&data.name_of(id));
            json!({ "id": id, "first_name": first, "last_name": last, "email": email(peer_of(id)) })
        })
        .collect();
    json!({ "names": names })
}

fn team(data: &Data) -> Value {
    let Some(space) = team_space(data) else { return json!({}) };
    let owner = data
        .store
        .read(&space.id, |doc| doc.get_map("space").get("owner").map(|v| v.get_deep_value()))
        .ok()
        .flatten()
        .and_then(|v| serde_json::to_value(v).ok())
        .and_then(|v| v.as_str().map(str::to_owned))
        .or_else(|| space.members.keys().next().cloned())
        .unwrap_or_default();
    let me = data.me().0;
    let members: Vec<Value> = space
        .members
        .keys()
        .map(|peer| {
            // Everyone in a team can manage it: there is no server to enforce ranks.
            let role = if *peer == owner { "owner" } else { "admin" };
            json!({ "user_id": user_id(peer), "team_id": space.id, "role": role, "plan": "Free" })
        })
        .collect();
    json!({
        "team": {
            "id": space.id,
            "name": space.name,
            "slug": "team",
            "owner_id": user_id(if space.members.contains_key(&owner) { &owner } else { &me }),
            "allow_non_admin_invites": true,
            "crm_enabled": false,
            "enterprise": false,
            "prevent_completing_blocked_tasks": false,
        },
        "members": members,
        "crm_member_access": {},
    })
}

pub(crate) fn router() -> Router<Shared> {
    Router::new()
        .route(
            "/auth/user/legacy_user_permissions",
            get(|State(s): State<Shared>| async move { ok(identity(&s.data)) }),
        )
        .route(
            "/auth/user/me",
            get(|State(s): State<Shared>| async move {
                ok(json!({ "user_id": s.data.my_user_id(), "permissions": [] }))
            }),
        )
        .route("/auth/user/language", get(|| async { ok(json!({ "language": null })) }))
        .route(
            "/auth/user/name",
            get(|State(s): State<Shared>| async move {
                let (me, name) = s.data.me();
                let (first, last) = name_parts(&name);
                ok(json!({ "id": user_id(&me), "first_name": first, "last_name": last }))
            }),
        )
        .route("/auth/user/get_names_with_email", post(post_names))
        .route("/auth/user/profile_pictures", post(post_pictures))
        .route("/auth/system-status", get(|| async { ok(json!({ "status": "operational" })) }))
        // There is no session to renew and nothing asleep to wake.
        .route("/auth/jwt/refresh", post(|| async { ok(json!({})) }))
        .route("/dss/sync_service/wakeup", post(|| async { ok(json!({ "dispatched": 0 })) }))
        .route("/dss/bots", get(|| async { ok(json!([])) }))
        // No agents live in this app; the page asks all the same.
        .route("/dss/agents", get(|| async { ok(json!([])) }))
        .route("/dss/harnesses/directory", get(|| async { ok(json!([])) }))
        .route("/auth/team", get(|State(s): State<Shared>| async move { ok(team(&s.data)) }))
        .route(
            "/auth/team/user",
            get(|State(s): State<Shared>| async move {
                let team = team(&s.data);
                ok(match team.get("team") {
                    Some(t) => json!([t]),
                    None => json!([]),
                })
            }),
        )
        .route("/auth/team/user/invites", get(|| async { ok(json!({ "invites": [] })) }))
        .route("/auth/team/invites", get(|| async { ok(json!({ "invites": [] })) }))
}

async fn post_names(State(s): State<Shared>, bytes: Bytes) -> Answer {
    ok(names(&s.data, &body(&bytes)["user_ids"]))
}

async fn post_pictures(State(s): State<Shared>, bytes: Bytes) -> Answer {
    let mut pictures = Vec::new();
    for id in body(&bytes)["user_id_list"].as_array().into_iter().flatten() {
        let Some(id) = id.as_str() else { continue };
        let peer = peer_of(id);
        if s.data.ctx.link.avatar(peer).await.ok().flatten().is_some() {
            pictures.push(json!({ "id": id, "url": format!("/cowork/people/{peer}/avatar") }));
        }
    }
    ok(json!({ "pictures": pictures }))
}
