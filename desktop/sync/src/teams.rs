//! Teams that need no server: an invite code brings somebody in, and team mates find each other.
//!
//! The team's space document keeps, beside `members` and `former`: `roles` (peer to "admin"; the
//! owner is `space.owner`, everybody else a member), `codes` (peer to friend code, each written by
//! its own computer) and `space.secret`, what an invite code proves knowledge of.
//!
//! Joining: the newcomer becomes a friend of the member whose code it is, then tells them the secret
//! ([`TOPIC`]); that member checks it and writes the newcomer into the team, which replication
//! carries to everybody. Team mates who are not friends yet ring each other with the codes in the
//! document and accept one another, so no one person has to be on for the others to meet.
//!
//! Roles are honoured by this app. They are not yet enforced by signatures: a changed copy of the
//! app, run by a member, could ignore them.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use cowork_core::store::{SPACE_KIND, SpaceInfo};
use cowork_core::{Ctx, FriendState, LinkEvent, Me, SpaceKind, Store, peer_of, user_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::spaces::{self, PERSONAL};

pub const TOPIC: &str = "cowork/team";
const PREFIX: &str = "TEAM1";
const JOINS: &str = "team-joins";
/// What this computer remembers for itself about its teams: `owners` (the owner each team had when it
/// was first seen here) and `friends` (who became a friend through a team, not by choice). Signed
/// permissions will need to know whom to believe and which friendships to undo.
const NOTES: &str = "team-notes";
const TICK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Admin,
    Member,
}

fn entry(store: &Store, id: &str, map: &str, key: &str) -> Option<String> {
    store
        .read(id, |doc| doc.get_map(map).get(key).map(|v| v.get_deep_value()))
        .ok()
        .flatten()
        .and_then(|v| v.into_string().ok())
        .map(|s| s.to_string())
}

fn put(store: &Store, id: &str, map: &str, key: &str, value: Option<&str>) -> Result<()> {
    store.write(id, |doc| {
        let map = doc.get_map(map);
        match value {
            Some(value) => map.insert(key, value)?,
            None => map.delete(key)?,
        }
        Ok(())
    })
}

/// Every shared space of several people this person is in: teams, and the groups behind channels.
fn shared(store: &Store, me: &str) -> Vec<SpaceInfo> {
    store
        .of_kind(SPACE_KIND)
        .iter()
        .filter_map(|meta| store.space(&meta.id))
        .filter(|s| s.kind == SpaceKind::Team && s.members.contains_key(me))
        .collect()
}

/// The teams this person is in, oldest first; not the groups made for one channel.
pub fn mine(store: &Store, me: &str) -> Vec<SpaceInfo> {
    let mut teams: Vec<_> = shared(store, me)
        .into_iter()
        .filter(|s| {
            !store
                .read(&s.id, |doc| doc.get_map("space").get("group").is_some())
                .unwrap_or(false)
        })
        .collect();
    teams.sort_by_key(|s| store.meta(&s.id).map(|m| m.created));
    teams
}

/// The team the page shows. One at a time, as upstream has it.
pub fn current(store: &Store, me: &str) -> Option<SpaceInfo> {
    mine(store, me).into_iter().next()
}

pub fn owner(store: &Store, team: &SpaceInfo) -> String {
    entry(store, &team.id, "space", "owner")
        .filter(|o| team.members.contains_key(o))
        // Teams made before owners were written down, and teams whose owner is gone.
        .or_else(|| team.members.keys().find(|p| role_entry(store, &team.id, p)).cloned())
        .or_else(|| team.members.keys().next().cloned())
        .unwrap_or_default()
}

fn role_entry(store: &Store, id: &str, peer: &str) -> bool {
    entry(store, id, "roles", peer).as_deref() == Some("admin")
}

pub fn role(store: &Store, team: &SpaceInfo, peer: &str) -> Role {
    if owner(store, team) == peer {
        Role::Owner
    } else if role_entry(store, &team.id, peer) {
        Role::Admin
    } else {
        Role::Member
    }
}

/// The team, if `me` may manage it.
fn manage(store: &Store, id: &str, me: &str) -> Result<SpaceInfo> {
    let team = store
        .space(id)
        .filter(|t| t.kind == SpaceKind::Team && t.members.contains_key(me))
        .ok_or_else(|| anyhow!("you are not in that team"))?;
    if role(store, &team, me) == Role::Member {
        bail!("only the team's owner and admins can do that");
    }
    Ok(team)
}

pub fn create(store: &Store, me: &Me, name: &str) -> Result<String> {
    if current(store, &me.id).is_some() {
        bail!("you are already in a team; leave it first");
    }
    let id = spaces::create_team(store, name, &[(me.id.clone(), me.name.clone())])?;
    put(store, &id, "codes", &me.id, Some(&me.code))?;
    Ok(id)
}

pub fn set_role(store: &Store, id: &str, me: &str, peer: &str, admin: bool) -> Result<()> {
    let team = manage(store, id, me)?;
    if !team.members.contains_key(peer) {
        bail!("they are not in that team");
    }
    if owner(store, &team) == peer {
        bail!("the owner stays the owner");
    }
    put(store, id, "roles", peer, admin.then_some("admin"))
}

/// Takes `peer` out; `peer` being `me` is leaving. Removing somebody else ends the invite codes, so
/// that they cannot come back with one they still have.
pub fn remove(store: &Store, id: &str, me: &str, peer: &str) -> Result<()> {
    if peer == me {
        let team = store.space(id).ok_or_else(|| anyhow!("no such team"))?;
        if owner(store, &team) == me {
            let next = team
                .members
                .keys()
                .filter(|p| p.as_str() != me)
                .max_by_key(|p| role_entry(store, id, p))
                .cloned();
            if let Some(next) = next {
                put(store, id, "space", "owner", Some(&next))?;
            }
        }
        return spaces::remove_member(store, id, me, me);
    }
    let team = manage(store, id, me)?;
    if owner(store, &team) == peer {
        bail!("the owner cannot be removed");
    }
    put(store, id, "space", "secret", None)?;
    put(store, id, "roles", peer, None)?;
    spaces::remove_member(store, id, me, peer)
}

/// Ends a team: everybody is out of it, which is how each of them hears.
pub fn end(store: &Store, id: &str, me: &str) -> Result<()> {
    let team = manage(store, id, me)?;
    if owner(store, &team) != me {
        bail!("only the owner can delete the team");
    }
    put(store, id, "space", "secret", None)?;
    for peer in team.members.keys().filter(|p| p.as_str() != me) {
        spaces::remove_member(store, id, me, peer)?;
    }
    spaces::remove_member(store, id, me, me)
}

/// What an invite code says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub secret: String,
    pub team: String,
    /// The member whose computer lets the newcomer in.
    pub inviter: String,
    pub name: String,
    /// That member's friend code.
    pub code: String,
}

impl Invite {
    pub fn encode(&self) -> String {
        let name = URL_SAFE_NO_PAD.encode(&self.name);
        format!("{PREFIX}.{}.{}.{}.{name}.{}", self.secret, self.team, self.inviter, self.code)
    }

    pub fn decode(text: &str) -> Option<Self> {
        // Pasted codes pick up spaces and line breaks.
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let mut parts = text.splitn(6, '.');
        if parts.next()? != PREFIX {
            return None;
        }
        let secret = parts.next()?.to_owned();
        let team = parts.next()?.to_owned();
        let inviter = parts.next()?.to_owned();
        let name = String::from_utf8(URL_SAFE_NO_PAD.decode(parts.next()?).ok()?).ok()?;
        let code = parts.next()?.to_owned();
        let whole = !(secret.is_empty() || team.is_empty() || inviter.is_empty() || code.is_empty());
        whole.then_some(Self { secret, team, inviter, name, code })
    }
}

/// The team's invite code, leading to this computer; none while invites are off.
pub fn invite_code(store: &Store, id: &str, me: &Me) -> Option<String> {
    let team = store.space(id).filter(|t| t.members.contains_key(&me.id))?;
    let secret = entry(store, id, "space", "secret")?;
    let invite = Invite {
        secret,
        team: team.id,
        inviter: me.id.clone(),
        name: team.name,
        code: me.code.clone(),
    };
    Some(invite.encode())
}

/// A new code. Any member may make the first; replacing one, which stops those already handed out,
/// is for the owner and admins.
pub fn new_invite_code(store: &Store, id: &str, me: &Me) -> Result<String> {
    if entry(store, id, "space", "secret").is_some() {
        manage(store, id, &me.id)?;
    }
    put(store, id, "space", "secret", Some(&uuid::Uuid::new_v4().simple().to_string()))?;
    invite_code(store, id, me).ok_or_else(|| anyhow!("you are not in that team"))
}

pub fn stop_invites(store: &Store, id: &str, me: &str) -> Result<()> {
    manage(store, id, me)?;
    put(store, id, "space", "secret", None)
}

fn personal_doc(store: &Store, id: &str, kind: &str) -> Result<()> {
    if store.meta(id).is_none() {
        store.create(id, PERSONAL, kind)?;
    }
    Ok(())
}

/// Writes a note once; what was first seen is kept.
fn note(store: &Store, map: &str, key: &str, value: &str) {
    let written = personal_doc(store, NOTES, "teamNotes").and_then(|()| match entry(store, NOTES, map, key) {
        Some(_) => Ok(()),
        None => put(store, NOTES, map, key, Some(value)),
    });
    if let Err(e) = written {
        tracing::warn!("could not note {map} {key}: {e}");
    }
}

pub fn noted(store: &Store, map: &str, key: &str) -> Option<String> {
    entry(store, NOTES, map, key)
}

/// The invitations accepted here that nobody has answered yet.
pub fn pending(store: &Store) -> Vec<Invite> {
    store
        .read(JOINS, |doc| doc.get_map("joins").get_deep_value())
        .ok()
        .and_then(|v| serde_json::to_value(v).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|m| {
            m.values()
                .filter_map(|v| Invite::decode(v.as_str()?))
                .collect()
        })
        .unwrap_or_default()
}

fn set_pending(store: &Store, team: &str, invite: Option<&Invite>) -> Result<()> {
    personal_doc(store, JOINS, "teamJoins")?;
    put(store, JOINS, "joins", team, invite.map(Invite::encode).as_deref())
}

/// Takes an invite code somebody was given. Says whether they are in that team already; if not, the
/// background task sees the rest through.
pub fn join(ctx: &Ctx, text: &str) -> Result<(Invite, bool)> {
    let me = ctx.link.me().ok_or_else(|| anyhow!("still starting"))?;
    let invite = Invite::decode(text).ok_or_else(|| anyhow!("that is not a team invite code"))?;
    if ctx.store.space(&invite.team).is_some_and(|t| t.members.contains_key(&me.id)) {
        return Ok((invite, true));
    }
    if current(&ctx.store, &me.id).is_some() {
        bail!("you are already in a team; leave it first");
    }
    if invite.inviter == me.id {
        bail!("that is your own invite code");
    }
    for other in pending(&ctx.store) {
        set_pending(&ctx.store, &other.team, None)?;
    }
    set_pending(&ctx.store, &invite.team, Some(&invite))?;
    Ok((invite, false))
}

/// Starts the joining and meeting, on the current tokio runtime.
pub(crate) fn start(ctx: Ctx) {
    let events = ctx.link.events();
    let changes = ctx.store.subscribe();
    tokio::spawn(async move {
        let (mut events, mut changes) = (events, changes);
        // Who has been rung, and whose invitation was followed, since the app started.
        let mut rung = HashSet::new();
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Ok(LinkEvent::Message { peer, topic, data }) if topic == TOPIC => heard(&ctx, &peer, &data),
                    Ok(LinkEvent::Friends) | Err(RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(RecvError::Closed) => break,
                },
                change = changes.recv() => match change {
                    Ok(change) if change.kind == SPACE_KIND || change.kind == "teamJoins" => {}
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                },
                _ = tick.tick() => {}
            }
            tend(&ctx, &mut rung).await;
        }
    });
}

/// A newcomer's word that they have our invite code.
fn heard(ctx: &Ctx, peer: &str, data: &[u8]) {
    let (Some(me), Ok(message)) = (ctx.link.me(), serde_json::from_slice::<Value>(data)) else {
        return;
    };
    let (Some(id), Some(secret)) = (message["team"].as_str(), message["secret"].as_str()) else {
        return;
    };
    let Some(team) = ctx.store.space(id).filter(|t| t.members.contains_key(&me.id)) else {
        return;
    };
    if team.members.contains_key(peer) || entry(&ctx.store, id, "space", "secret").as_deref() != Some(secret) {
        return;
    }
    let Some(friend) = ctx.link.friends().into_iter().find(|f| f.id == peer && f.state == FriendState::Friend) else {
        return;
    };
    if let Err(e) = spaces::invite(&ctx.store, id, &me.id, peer, &friend.name) {
        tracing::warn!("could not add {peer} to the team: {e}");
    }
}

/// Brings things up to date: our code in our teams, requests we can answer, team mates we have not
/// met and invitations we are waiting on.
async fn tend(ctx: &Ctx, rung: &mut HashSet<String>) {
    let Some(me) = ctx.link.me() else { return };
    let spaces = shared(&ctx.store, &me.id);
    for space in &spaces {
        if !me.code.is_empty()
            && entry(&ctx.store, &space.id, "codes", &me.id).as_deref() != Some(&me.code)
            && let Err(e) = put(&ctx.store, &space.id, "codes", &me.id, Some(&me.code))
        {
            tracing::warn!("could not write our code: {e}");
        }
        note(&ctx.store, "owners", &space.id, &owner(&ctx.store, space));
    }

    let friends = ctx.link.friends();
    for friend in &friends {
        let FriendState::Incoming { request_id, note: said } = &friend.state else { continue };
        // The team they are a member of already, or the one whose invite secret they sent.
        let team = spaces.iter().find(|s| {
            s.members.contains_key(&friend.id)
                || said.strip_prefix("team:").is_some_and(|secret| {
                    entry(&ctx.store, &s.id, "space", "secret").as_deref() == Some(secret)
                })
        });
        if let Some(team) = team {
            match ctx.link.respond(request_id, true).await {
                Ok(()) => note(&ctx.store, "friends", &friend.id, &team.id),
                Err(e) => tracing::debug!("could not accept {}: {e}", friend.id),
            }
        }
    }

    let known = |id: &str| friends.iter().any(|f| f.id == id);
    for space in &spaces {
        for peer in space.members.keys().filter(|p| **p != me.id && !known(p)) {
            if rung.contains(peer) {
                continue;
            }
            let Some(code) = entry(&ctx.store, &space.id, "codes", peer) else { continue };
            rung.insert(peer.clone());
            note(&ctx.store, "friends", peer, &space.id);
            if let Err(e) = ctx.link.add_friend(&code, "teammate").await {
                tracing::debug!("could not reach team mate {peer}: {e}");
                rung.remove(peer);
            }
        }
    }

    for invite in pending(&ctx.store) {
        if spaces.iter().any(|s| s.id == invite.team) {
            if let Err(e) = set_pending(&ctx.store, &invite.team, None) {
                tracing::warn!("could not clear an invitation: {e}");
            }
            continue;
        }
        match friends.iter().find(|f| f.id == invite.inviter) {
            Some(f) if f.state == FriendState::Friend => {
                if f.online {
                    let message = json!({ "t": "join", "team": invite.team, "secret": invite.secret });
                    if let Err(e) = ctx.link.send(&f.id, TOPIC, message.to_string().into_bytes()).await {
                        tracing::debug!("could not ask to join: {e}");
                    }
                }
            }
            Some(f) if matches!(f.state, FriendState::Incoming { .. }) => {
                if let FriendState::Incoming { request_id, .. } = &f.state {
                    let _ = ctx.link.respond(request_id, true).await;
                }
            }
            // Asked already: the network keeps knocking until they answer.
            Some(_) => {}
            None => {
                let asked = format!("join:{}:{}", invite.team, invite.secret);
                note(&ctx.store, "friends", &invite.inviter, &invite.team);
                if rung.insert(asked.clone())
                    && let Err(e) = ctx.link.add_friend(&invite.code, &format!("team:{}", invite.secret)).await
                {
                    tracing::debug!("could not reach the inviter: {e}");
                    rung.remove(&asked);
                }
            }
        }
    }
}

// ---- the routes upstream's team pages call ----

struct Fail(StatusCode, String);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1, "message": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Self {
        Fail(StatusCode::BAD_REQUEST, e.to_string())
    }
}

type Answer = Result<Json<Value>, Fail>;

fn me(ctx: &Ctx) -> Result<Me, Fail> {
    ctx.link.me().ok_or_else(|| Fail(StatusCode::SERVICE_UNAVAILABLE, "still starting".into()))
}

fn my_team(ctx: &Ctx) -> Result<(Me, SpaceInfo), Fail> {
    let me = me(ctx)?;
    let team = current(&ctx.store, &me.id).ok_or_else(|| Fail(StatusCode::NOT_FOUND, "you are not in a team".into()))?;
    Ok((me, team))
}

fn team_json(store: &Store, team: &SpaceInfo) -> Value {
    json!({
        "id": team.id,
        "name": team.name,
        "slug": "team",
        "owner_id": user_id(&owner(store, team)),
        "allow_non_admin_invites": true,
        "crm_enabled": false,
        "enterprise": false,
        "prevent_completing_blocked_tasks": false,
    })
}

async fn get_team(State(ctx): State<Ctx>) -> Answer {
    let Ok((_, team)) = my_team(&ctx) else { return Ok(Json(json!({}))) };
    let members: Vec<Value> = team
        .members
        .keys()
        .map(|peer| {
            let role = role(&ctx.store, &team, peer);
            json!({ "user_id": user_id(peer), "team_id": team.id, "role": role, "plan": "Free" })
        })
        .collect();
    Ok(Json(json!({ "team": team_json(&ctx.store, &team), "members": members, "crm_member_access": {} })))
}

async fn user_teams(State(ctx): State<Ctx>) -> Answer {
    Ok(Json(match my_team(&ctx) {
        Ok((_, team)) => json!([team_json(&ctx.store, &team)]),
        Err(_) => json!([]),
    }))
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

async fn create_team(State(ctx): State<Ctx>, Json(body): Json<Named>) -> Answer {
    let me = me(&ctx)?;
    let id = create(&ctx.store, &me, &body.name)?;
    let team = ctx.store.space(&id).ok_or_else(|| anyhow!("the team was not made"))?;
    Ok(Json(team_json(&ctx.store, &team)))
}

#[derive(Deserialize)]
struct RoleUpdate {
    team_user_id: String,
    role: String,
}

#[derive(Deserialize)]
struct TeamPatch {
    name: Option<String>,
    user_role_updates: Option<Vec<RoleUpdate>>,
}

async fn patch_team(State(ctx): State<Ctx>, Json(body): Json<TeamPatch>) -> Answer {
    let (me, team) = my_team(&ctx)?;
    if let Some(name) = body.name {
        manage(&ctx.store, &team.id, &me.id)?;
        spaces::rename_team(&ctx.store, &team.id, &me.id, &name)?;
    }
    for update in body.user_role_updates.unwrap_or_default() {
        set_role(&ctx.store, &team.id, &me.id, peer_of(&update.team_user_id), update.role != "member")?;
    }
    Ok(Json(json!({})))
}

async fn delete_team(State(ctx): State<Ctx>) -> Answer {
    let (me, team) = my_team(&ctx)?;
    end(&ctx.store, &team.id, &me.id)?;
    Ok(Json(json!({})))
}

async fn remove_member(State(ctx): State<Ctx>, Path(user): Path<String>) -> Answer {
    let (me, team) = my_team(&ctx)?;
    remove(&ctx.store, &team.id, &me.id, peer_of(&user))?;
    Ok(Json(json!({})))
}

async fn get_code(State(ctx): State<Ctx>) -> Answer {
    let (me, team) = my_team(&ctx)?;
    Ok(Json(json!({ "token": invite_code(&ctx.store, &team.id, &me) })))
}

async fn make_code(State(ctx): State<Ctx>) -> Answer {
    let (me, team) = my_team(&ctx)?;
    Ok(Json(json!({ "token": new_invite_code(&ctx.store, &team.id, &me)? })))
}

async fn drop_code(State(ctx): State<Ctx>) -> Answer {
    let (me, team) = my_team(&ctx)?;
    stop_invites(&ctx.store, &team.id, &me.id)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

async fn preview(Json(body): Json<Token>) -> Answer {
    let invite = Invite::decode(&body.token)
        .ok_or_else(|| Fail(StatusCode::NOT_FOUND, "that is not a team invite code".into()))?;
    Ok(Json(json!({ "team_id": invite.team, "team_name": invite.name })))
}

async fn join_team(State(ctx): State<Ctx>, Json(body): Json<Token>) -> Answer {
    let (invite, already) = join(&ctx, &body.token)?;
    Ok(Json(json!({ "team_id": invite.team, "already_member": already })))
}

async fn waiting(State(ctx): State<Ctx>) -> Answer {
    let joins: Vec<Value> = pending(&ctx.store)
        .into_iter()
        .map(|i| json!({ "team_id": i.team, "team_name": i.name }))
        .collect();
    Ok(Json(json!({ "joins": joins })))
}

async fn give_up(State(ctx): State<Ctx>, Path(id): Path<String>) -> Answer {
    set_pending(&ctx.store, &id, None)?;
    Ok(Json(json!({})))
}

pub(crate) fn router() -> Router<Ctx> {
    let none = || async { Json(json!({ "invites": [] })) };
    Router::new()
        .route("/auth/team", get(get_team).post(create_team).patch(patch_team).delete(delete_team))
        .route("/auth/team/user", get(user_teams))
        .route("/auth/team/user/invites", get(none))
        .route("/auth/team/invites", get(none))
        .route("/auth/team/remove/{user}", delete(remove_member))
        .route("/auth/team/invite-link", get(get_code).post(make_code).delete(drop_code))
        .route("/auth/team/invite-link/team", post(preview))
        .route("/auth/team/invite-link/join", post(join_team))
        .route("/cowork/team/joins", get(waiting))
        .route("/cowork/team/joins/{id}", delete(give_up))
}
