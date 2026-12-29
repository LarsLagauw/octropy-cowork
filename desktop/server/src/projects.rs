//! Folders (upstream calls them projects), the previews links show, and the access requests nobody
//! here has to make: whoever is in a space has its things.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::data::{Data, Item, new_id, time};
use crate::{Answer, Fail, Shared, body, items, ok};

fn project(item: &Item) -> Value {
    json!({
        "id": item.id, "name": item.name(), "userId": item.owner(), "parentId": item.parent(),
        "createdAt": time(item.created), "updatedAt": time(item.updated()),
        "deletedAt": item.trashed().map(time), "type": "project",
    })
}

/// An item in upstream's REST form.
fn listed(item: &Item) -> Value {
    if item.kind == "folder" {
        return project(item);
    }
    json!({
        "type": "document", "id": item.id, "name": item.name(), "owner": item.owner(),
        "fileType": item.text("fileType"), "projectId": item.parent(), "documentVersionId": 1,
        "createdAt": time(item.created), "updatedAt": time(item.updated()),
        "deletedAt": item.trashed().map(time),
    })
}

/// The trash, most recently trashed first.
async fn trashed(State(server): State<Shared>) -> Answer {
    let mut all = server.data.items(&["document", "task", "file", "folder"]);
    all.retain(|i| i.trashed().is_some());
    all.sort_by_key(|i| std::cmp::Reverse(i.trashed()));
    let items: Vec<Value> = all.iter().map(listed).collect();
    ok(json!({ "data": { "items": items, "next_cursor": null }, "error": false }))
}

fn folder(data: &Data, id: &str) -> Result<Item, Fail> {
    data.item(id).filter(|i| i.kind == "folder").ok_or_else(Fail::not_found)
}

async fn create(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let parent = request["projectParentId"].as_str().filter(|p| !p.is_empty());
    let item = data.create(
        &new_id(),
        &data.space_for_parent(parent),
        "folder",
        json!({ "name": request["name"].as_str().unwrap_or_default(), "parent": parent }),
    )?;
    ok(json!({ "data": project(&item), "error": false }))
}

async fn one(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let item = folder(&server.data, &id)?;
    ok(json!({ "data": { "projectMetadata": project(&item), "userAccessLevel": "owner" }, "error": false }))
}

async fn content(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    folder(data, &id)?;
    let inside: Vec<Value> = items::children(data, &id)
        .iter()
        .filter(|i| i.trashed().is_none())
        .map(|i| json!({ "item": listed(i), "userAccessLevel": "owner" }))
        .collect();
    ok(json!({ "data": inside, "error": false }))
}

async fn permissions(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let item = folder(&server.data, &id)?;
    ok(json!({ "id": item.id, "owner": item.owner(), "channelSharePermissions": [] }))
}

async fn access_level(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    folder(&server.data, &id)?;
    ok(json!("owner"))
}

/// The names of the folders above an item, outermost first.
fn path_of(data: &Data, item: &Item) -> Vec<String> {
    let mut path = Vec::new();
    let mut up = item.parent().map(str::to_owned);
    while let Some(parent) = up.and_then(|id| data.item(&id)) {
        up = parent.parent().map(str::to_owned);
        path.insert(0, parent.name().to_owned());
        if path.len() > 32 {
            break;
        }
    }
    path
}

async fn project_previews(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let previews: Vec<Value> = body(&bytes)["projectIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|id| match folder(data, id) {
            Ok(item) => json!({
                "access": "access", "id": id, "name": item.name(), "owner": item.owner(),
                "path": path_of(data, &item), "updatedAt": time(item.updated()),
            }),
            Err(_) => json!({ "access": "does_not_exist", "id": id }),
        })
        .collect();
    ok(json!({ "previews": previews }))
}

async fn document_previews(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let previews: Vec<Value> = body(&bytes)["document_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|id| match data.item(id) {
            Some(item) => json!({
                "type": "access", "document_id": id, "document_name": item.name(),
                "file_type": item.text("fileType"), "owner": item.owner(),
                "sub_type": (item.kind == "task").then_some("task"),
                "appearance": item.meta.get("appearance"), "updated_at": time(item.updated()),
            }),
            None => json!({ "type": "does_not_exist", "document_id": id }),
        })
        .collect();
    ok(json!({ "previews": previews }))
}

pub(crate) fn router() -> Router<Shared> {
    Router::new()
        .route("/dss/recents/deleted", get(trashed))
        .route("/dss/projects", post(create))
        .route("/dss/projects/preview", post(project_previews))
        .route("/dss/projects/{id}", get(one))
        .route("/dss/projects/{id}/content", get(content))
        .route("/dss/projects/{id}/permissions", get(permissions))
        .route("/dss/projects/{id}/access_level", get(access_level))
        .route("/dss/documents/preview", post(document_previews))
        .route(
            "/dss/entities/{kind}/{id}/access-requests",
            get(|State(s): State<Shared>| async move {
                // Without an access level the page takes it that this person may not look.
                ok(json!({
                    "accessLevel": "owner", "canReview": false, "owner": s.data.my_user_id(),
                    "pendingCount": 0, "requests": [], "supportedLevels": [], "mine": null,
                }))
            }),
        )
        .route("/dss/entities/{kind}/{id}/direct-access", get(|| async { ok(json!([])) }))
}
