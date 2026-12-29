//! `/cowork/profile`, `/cowork/people` and `/cowork/spaces`: who you are, who you know and the
//! teams you share. Changes to spaces are written to the store; replication picks them up.

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cowork_core::{Ctx, Friend, FriendState, Me, peer_of};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::spaces;

struct Fail(StatusCode, String);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Self {
        Fail(StatusCode::BAD_REQUEST, e.to_string())
    }
}

type Answer<T = Value> = Result<Json<T>, Fail>;

fn done() -> Answer {
    Ok(Json(json!({})))
}

fn me(ctx: &Ctx) -> Result<Me, Fail> {
    ctx.link
        .me()
        .ok_or_else(|| Fail(StatusCode::SERVICE_UNAVAILABLE, "still starting".into()))
}

/// A friend, by peer id or by the id the page's own parts use.
fn friend(ctx: &Ctx, id: &str) -> Result<Friend, Fail> {
    let id = peer_of(id);
    ctx.link
        .friends()
        .into_iter()
        .find(|f| f.id == id && f.state == FriendState::Friend)
        .ok_or_else(|| Fail(StatusCode::BAD_REQUEST, "add them as a friend first".into()))
}

pub fn router(ctx: Ctx) -> Router {
    Router::new()
        .route("/cowork/profile", get(profile).put(set_profile))
        .route("/cowork/people", get(people).post(add_friend))
        .route("/cowork/people/requests/{id}", post(respond))
        .route("/cowork/people/{id}", delete(remove_friend))
        .route("/cowork/people/{id}/avatar", get(picture))
        .merge(crate::teams::router())
        .route("/cowork/spaces", get(teams).post(create_team))
        .route("/cowork/spaces/{id}", patch(rename_team))
        .route("/cowork/spaces/{id}/members", post(invite))
        .route("/cowork/spaces/{id}/members/{peer}", delete(remove_member))
        .route("/cowork/spaces/{id}/leave", post(leave))
        .with_state(ctx)
}

async fn profile(State(ctx): State<Ctx>) -> Answer {
    let me = me(&ctx)?;
    let has_picture = ctx.link.avatar(&me.id).await?.is_some();
    Ok(Json(json!({
        "id": me.id,
        "name": me.name,
        "code": me.code,
        "hasPicture": has_picture,
    })))
}

#[derive(Deserialize)]
struct Profile {
    name: String,
    /// Base64. Left out: keep the picture. `null`: remove it.
    #[serde(default, deserialize_with = "present")]
    picture: Option<Option<String>>,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(d).map(Some)
}

async fn set_profile(State(ctx): State<Ctx>, Json(body): Json<Profile>) -> Answer {
    let me = me(&ctx)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(Fail(StatusCode::BAD_REQUEST, "enter your name".into()));
    }
    let picture = match body.picture {
        None => ctx.link.avatar(&me.id).await?,
        Some(None) => None,
        Some(Some(text)) => {
            let bytes = STANDARD
                .decode(text)
                .map_err(|_| Fail(StatusCode::BAD_REQUEST, "not a picture".into()))?;
            if mime(&bytes).is_none() {
                return Err(Fail(StatusCode::BAD_REQUEST, "use a PNG or JPEG".into()));
            }
            Some(bytes)
        }
    };
    ctx.link.set_profile(name, picture).await?;
    done()
}

fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    }
}

async fn people(State(ctx): State<Ctx>) -> Answer {
    Ok(Json(
        json!({ "me": ctx.link.me(), "friends": ctx.link.friends() }),
    ))
}

#[derive(Deserialize)]
struct NewFriend {
    code: String,
    #[serde(default)]
    note: String,
}

async fn add_friend(State(ctx): State<Ctx>, Json(body): Json<NewFriend>) -> Answer {
    ctx.link
        .add_friend(body.code.trim(), body.note.trim())
        .await?;
    done()
}

#[derive(Deserialize)]
struct Reply {
    accept: bool,
}

async fn respond(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    Json(body): Json<Reply>,
) -> Answer {
    ctx.link.respond(&id, body.accept).await?;
    done()
}

async fn remove_friend(State(ctx): State<Ctx>, Path(id): Path<String>) -> Answer {
    ctx.link.remove_friend(peer_of(&id)).await?;
    done()
}

async fn picture(State(ctx): State<Ctx>, Path(id): Path<String>) -> Result<Response, Fail> {
    let bytes = ctx.link.avatar(peer_of(&id)).await?;
    match bytes.as_deref().and_then(mime).zip(bytes) {
        Some((mime, bytes)) => Ok((
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            bytes,
        )
            .into_response()),
        None => Err(Fail(StatusCode::NOT_FOUND, "no picture".into())),
    }
}

async fn teams(State(ctx): State<Ctx>) -> Answer {
    let me = me(&ctx)?;
    let friends = ctx.link.friends();
    let teams: Vec<Value> = spaces::teams(&ctx.store, &me.id)
        .into_iter()
        .map(|space| {
            let members: Vec<Value> = space
                .members
                .iter()
                .map(|(id, name)| {
                    let friend = friends
                        .iter()
                        .find(|f| &f.id == id && f.state == FriendState::Friend);
                    json!({
                        "id": id,
                        "name": friend.map(|f| &f.name).unwrap_or(name),
                        "me": *id == me.id,
                        "friend": friend.is_some(),
                        "online": *id == me.id || friend.is_some_and(|f| f.online),
                    })
                })
                .collect();
            json!({ "id": space.id, "name": space.name, "members": members })
        })
        .collect();
    Ok(Json(json!({ "spaces": teams })))
}

#[derive(Deserialize)]
struct NewTeam {
    name: String,
    #[serde(default)]
    members: Vec<String>,
}

async fn create_team(State(ctx): State<Ctx>, Json(body): Json<NewTeam>) -> Answer {
    let me = me(&ctx)?;
    let mut members = vec![(me.id, me.name)];
    for id in &body.members {
        let friend = friend(&ctx, id)?;
        members.push((friend.id, friend.name));
    }
    let id = spaces::create_team(&ctx.store, &body.name, &members)?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
struct Rename {
    name: String,
}

async fn rename_team(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    Json(body): Json<Rename>,
) -> Answer {
    spaces::rename_team(&ctx.store, &id, &me(&ctx)?.id, &body.name)?;
    done()
}

#[derive(Deserialize)]
struct Invite {
    id: String,
}

async fn invite(
    State(ctx): State<Ctx>,
    Path(id): Path<String>,
    Json(body): Json<Invite>,
) -> Answer {
    let me = me(&ctx)?;
    let friend = friend(&ctx, &body.id)?;
    spaces::invite(&ctx.store, &id, &me.id, &friend.id, &friend.name)?;
    done()
}

async fn remove_member(State(ctx): State<Ctx>, Path((id, peer)): Path<(String, String)>) -> Answer {
    spaces::remove_member(&ctx.store, &id, &me(&ctx)?.id, peer_of(&peer))?;
    done()
}

async fn leave(State(ctx): State<Ctx>, Path(id): Path<String>) -> Answer {
    let me = me(&ctx)?.id;
    spaces::remove_member(&ctx.store, &id, &me, &me)?;
    done()
}
