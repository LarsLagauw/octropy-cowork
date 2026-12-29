//! Documents, tasks, snippets, canvases and uploaded files: what upstream's storage service
//! answered. A file's bytes are a blob named after their hash, which travels to friends with it.

use anyhow::{Result, anyhow};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::Router;
use base64::Engine;
use cowork_core::now_ms;
use serde_json::{Value, json};

use crate::account::team_space;
use crate::data::{PERSONAL, Data, Item, new_id, time};
use crate::items::content_id;
use crate::{done, Answer, Fail, Shared, body, items, lexdoc, ok, properties};

/// The largest upload taken.
const MAX_UPLOAD: usize = 2 << 30;

pub fn mime_of(file_type: &str) -> &'static str {
    match file_type.to_ascii_lowercase().as_str() {
        "md" => "text/markdown",
        "txt" | "log" => "text/plain; charset=utf-8",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// The hash, size and type of a file item's bytes.
pub fn file_facts(data: &Data, id: &str) -> Value {
    data.store.json(id).map(|v| v["file"].clone()).unwrap_or_default()
}

/// The empty shared content upstream starts these kinds of document with.
const CANVAS: &[u8] = include_bytes!("../../../static_assets/canvas-golden.1.bin");
const SPREADSHEET: &[u8] = include_bytes!("../../../static_assets/spreadsheet-golden.1.bin");

fn start_from(data: &Data, id: &str, snapshot: &[u8]) -> Result<()> {
    let content = ensure_content(data, id)?;
    data.store.write(&content, |doc| Ok(doc.import(snapshot).map(|_| ())?))
}

/// Makes an item's content document if it has none, in the item's space.
pub fn ensure_content(data: &Data, id: &str) -> Result<String> {
    let item = data.item(id).ok_or_else(|| anyhow!("no such item"))?;
    let content = content_id(id);
    if data.store.meta(&content).is_none() {
        data.store.create(&content, &item.space, "content")?;
    }
    Ok(content)
}

/// The markdown of a document or task.
pub fn markdown(data: &Data, id: &str) -> String {
    data.store
        .json(&content_id(id))
        .map(|json| lexdoc::to_markdown(&json))
        .unwrap_or_default()
}

/// Writes markdown into a document or task, in place of its text or after it.
pub fn write_markdown(data: &Data, id: &str, markdown: &str, append: bool) -> Result<()> {
    let content = ensure_content(data, id)?;
    data.store.write(&content, |doc| lexdoc::write(doc, markdown, append))?;
    data.update(id, json!({}))
}

/// The space a new item starts in: that of the folder it goes into, or the person's own.
fn home(data: &Data, folder: Option<&str>) -> String {
    data.space_for_parent(folder)
}

pub struct New<'a> {
    pub name: &'a str,
    pub file_type: &'a str,
    pub folder: Option<&'a str>,
    pub sub_type: Option<&'a str>,
}

/// A markdown document, task or snippet with its text.
pub fn create_text(data: &Data, kind: &str, new: New, text: &str) -> Result<Item> {
    let id = new_id();
    let space = home(data, new.folder);
    let item = data.create(
        &id,
        &space,
        kind,
        json!({ "name": new.name, "fileType": new.file_type, "parent": new.folder, "subType": new.sub_type }),
    )?;
    let content = ensure_content(data, &id)?;
    data.store.write(&content, |doc| lexdoc::write(doc, text, false))?;
    Ok(item)
}

pub fn metadata(data: &Data, item: &Item) -> Value {
    let project = item.parent().and_then(|p| data.item(p));
    let sub_type = if item.kind == "task" { Some("task") } else { item.text("subType") };
    let file = (item.kind == "file").then(|| file_facts(data, &item.id));
    json!({
        "documentId": item.id,
        "documentName": item.name(),
        "documentVersionId": 1,
        "fileType": item.text("fileType"),
        "owner": item.owner(),
        "projectId": project.as_ref().map(|p| p.id.clone()),
        "projectName": project.as_ref().map(|p| p.name().to_owned()),
        "sha": file.and_then(|f| f["hash"].as_str().map(str::to_owned)),
        "subType": sub_type,
        "createdAt": time(item.created),
        "updatedAt": time(item.updated()),
        "deletedAt": item.trashed().map(time),
        "appearance": item.meta.get("appearance"),
    })
}

/// A stand-in for upstream's signed token: the page reads its expiry, the cookie does the work.
fn permission_token(id: &str) -> String {
    let encode = |v: Value| base64::engine::general_purpose::STANDARD.encode(v.to_string());
    format!(
        "{}.{}.local",
        encode(json!({ "alg": "none" })),
        encode(json!({ "exp": 4_102_444_800_u64, "document_id": id }))
    )
}

fn item(data: &Data, id: &str) -> Result<Item, Fail> {
    data.item(id).ok_or_else(Fail::not_found)
}

fn created(data: &Data, item: &Item) -> Value {
    json!({
        "documentId": item.id,
        "documentMetadata": metadata(data, item),
        "token": permission_token(&item.id),
    })
}

fn text_of<'a>(request: &'a Value, key: &str) -> Option<&'a str> {
    request[key].as_str().filter(|s| !s.is_empty())
}

async fn create_markdown(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let item = create_text(
        data,
        "document",
        New {
            name: request["documentName"].as_str().unwrap_or_default(),
            file_type: "md",
            folder: text_of(&request, "projectId"),
            sub_type: None,
        },
        request["markdown"].as_str().unwrap_or_default(),
    )?;
    ok(created(data, &item))
}

async fn create_snippet(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let item = create_text(
        data,
        "document",
        New {
            name: request["name"].as_str().or(request["documentName"].as_str()).unwrap_or_default(),
            file_type: "md",
            folder: text_of(&request, "projectId"),
            sub_type: Some("snippet"),
        },
        request["markdown"].as_str().unwrap_or_default(),
    )?;
    ok(created(data, &item))
}

async fn create_task(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let folder = text_of(&request, "projectId");
    let item = create_text(
        data,
        "task",
        New {
            name: request["taskName"].as_str().unwrap_or_default(),
            file_type: "md",
            folder,
            sub_type: Some("task"),
        },
        request["markdown"].as_str().unwrap_or_default(),
    )?;
    for property in request["propertyValues"].as_array().into_iter().flatten() {
        if let (Some(id), Some(value)) =
            (property["propertyId"].as_str(), properties::from_set(&property["value"]))
        {
            data.set_property(&item.id, id, value)?;
        }
    }
    // Upstream shares a new task with the team unless it says not to.
    if folder.is_none()
        && request["shareWithTeam"].as_bool() != Some(false)
        && let Some(team) = team_space(data)
    {
        items::share(data, &item.id, &team.id)?;
    }
    let item = self::item(data, &item.id)?;
    let mut answer = created(data, &item);
    let snapshot = data.store.snapshot(&content_id(&item.id))?;
    answer["initialSnapshot"] = json!(base64::engine::general_purpose::STANDARD.encode(snapshot));
    ok(answer)
}

async fn create_canvas(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let id = new_id();
    let folder = text_of(&request, "projectId");
    let item = data.create(
        &id,
        &home(data, folder),
        "document",
        json!({ "name": request["documentName"].as_str().unwrap_or_default(), "fileType": "canvas", "parent": folder }),
    )?;
    start_from(data, &id, CANVAS)?;
    ok(created(data, &item))
}

/// An upload: makes the item and says where to send its bytes. Kinds the page fills through live
/// editing (spreadsheets) get no upload address.
async fn create(State(server): State<Shared>, headers: HeaderMap, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let (name, file_type) = split_name(
        request["documentName"].as_str().unwrap_or_default(),
        request["fileType"].as_str().unwrap_or_default(),
    );
    let file_type = file_type.as_str();
    let folder = text_of(&request, "projectId");
    let id = new_id();
    let native = file_type == "spreadsheet";
    let kind = if request["isTask"] == true {
        "task"
    } else if native || file_type == "md" {
        "document"
    } else {
        "file"
    };
    let item = data.create(
        &id,
        &home(data, folder),
        kind,
        json!({ "name": name, "fileType": (!file_type.is_empty()).then_some(file_type), "parent": folder }),
    )?;
    if native {
        start_from(data, &id, SPREADSHEET)?;
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    let upload = (!native).then(|| format!("http://{host}/dss/upload/{id}"));
    ok(json!({ "data": {
        "documentMetadata": metadata(data, &item),
        "presignedUrl": upload,
        "contentType": mime_of(file_type),
        "fileType": (!file_type.is_empty()).then_some(file_type),
    } }))
}

/// A file name and its type, the way they are stored: the extension apart from the name. The page
/// sends an upload's whole file name and leaves the type out.
pub(crate) fn split_name(name: &str, file_type: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, extension))
            if !stem.is_empty()
                && (1..=10).contains(&extension.len())
                && extension.chars().all(|c| c.is_ascii_alphanumeric())
                && (file_type.is_empty() || extension.eq_ignore_ascii_case(file_type)) =>
        {
            (stem.to_owned(), extension.to_ascii_lowercase())
        }
        _ => (name.to_owned(), file_type.to_owned()),
    }
}

/// Keeps a file item's bytes. An uploaded markdown file becomes a document with that text.
pub(crate) fn keep(data: &Data, id: &str, bytes: &[u8]) -> Result<()> {
    let item = data.item(id).ok_or_else(|| anyhow!("no such item"))?;
    let file_type = item.text("fileType").unwrap_or_default();
    if item.kind != "file" {
        let text = String::from_utf8_lossy(bytes);
        return write_markdown(data, id, &text, false);
    }
    let hash = data.store.put_blob(bytes)?;
    data.store.write(id, |doc| {
        let map = doc.get_map("file");
        map.insert("hash", hash.as_str())?;
        map.insert("name", item.name())?;
        map.insert("size", bytes.len() as i64)?;
        map.insert("mime", mime_of(file_type))?;
        Ok(())
    })?;
    data.update(id, json!({ "size": bytes.len() }))
}

async fn upload(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    item(&server.data, &id)?;
    keep(&server.data, &id, &bytes)?;
    ok(done())
}

async fn simple_save(State(server): State<Shared>, Path(id): Path<String>, mut form: Multipart) -> Answer {
    let data = &server.data;
    while let Some(field) = form.next_field().await.map_err(anyhow::Error::from)? {
        if field.name() == Some("file") {
            let bytes = field.bytes().await.map_err(anyhow::Error::from)?;
            keep(data, &id, &bytes)?;
        }
    }
    let item = item(data, &id)?;
    ok(json!({ "data": { "documentMetadata": metadata(data, &item), "success": true } }))
}

/// A file's bytes, under the type the item says.
pub async fn blob(State(server): State<Shared>, Path(id): Path<String>) -> Result<Response, Fail> {
    let data = &server.data;
    let item = item(data, &id)?;
    let facts = file_facts(data, &id);
    let hash = facts["hash"].as_str().ok_or_else(Fail::not_found)?;
    let bytes = data.store.blob(hash)?.ok_or_else(Fail::not_found)?;
    let file_type = item.text("fileType").unwrap_or_default();
    let file_name = if file_type.is_empty() || item.name().ends_with(&format!(".{file_type}")) {
        item.name().to_owned()
    } else {
        format!("{}.{file_type}", item.name())
    };
    let ascii: String = file_name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
    let headers = [
        (header::CONTENT_TYPE, mime_of(file_type).to_owned()),
        (header::CONTENT_DISPOSITION, format!("inline; filename=\"{ascii}\"")),
        // Somebody else's file must never run as part of the app.
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; sandbox".to_owned()),
    ];
    Ok((headers, bytes).into_response())
}

async fn get_metadata(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = item(data, &id)?;
    ok(json!({ "data": {
        "documentMetadata": metadata(data, &item),
        "userAccessLevel": "owner",
        "viewLocation": data.state("locations", &id),
    } }))
}

async fn get_version(state: State<Shared>, Path((id, _)): Path<(String, String)>) -> Answer {
    get_metadata(state, Path(id)).await
}

async fn edit(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    item(data, &id)?;
    if let Some(name) = request["documentName"].as_str() {
        items::rename(data, &id, name)?;
    }
    if request["sharePermission"].is_object() {
        items::set_sharing(data, &id, &request["sharePermission"])?;
    }
    if let Some(folder) = request.get("projectId") {
        items::move_to(data, &id, folder.as_str().filter(|f| !f.is_empty()))?;
    }
    ok(done())
}

async fn trash(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    item(&server.data, &id)?;
    items::trash(&server.data, &id, true)?;
    ok(done())
}

async fn location(State(server): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = item(data, &id)?;
    let basic = metadata(data, &item);
    if item.kind != "file" {
        return ok(json!({
            "type": "syncServiceContent",
            "metadata": basic,
            "content": { "state": "ready", "location": "sync_service" },
        }));
    }
    let ready = file_facts(data, &id)["hash"]
        .as_str()
        .is_some_and(|h| data.store.blob_path(h).is_ok_and(|p| p.exists()));
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    ok(json!({
        "type": "presignedUrl",
        "presignedUrl": format!("http://{host}/dss/blob/{id}"),
        "metadata": basic,
        "content": { "state": if ready { "ready" } else { "pending" }, "location": "object_storage" },
    }))
}

async fn permissions(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = item(data, &id)?;
    let shared = item.space != PERSONAL;
    let channels: Vec<Value> = data
        .items(&["channel"])
        .iter()
        .filter(|c| shared && c.space == item.space)
        .map(|c| json!({ "channel_id": c.id, "access_level": "edit" }))
        .collect();
    let team = team_space(data).filter(|t| t.id == item.space).map(|_| "edit");
    ok(json!({ "documentPermissions": {
        "id": item.id, "owner": item.owner(), "teamShareAccessLevel": team,
        "channelSharePermissions": channels,
    } }))
}

async fn token(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    item(&server.data, &id)?;
    ok(json!({ "token": permission_token(&id) }))
}

async fn viewed(State(server): State<Shared>, Path((_, id)): Path<(String, String)>) -> Answer {
    server.data.set_state("viewed", &id, json!(now_ms()))?;
    ok(done())
}

async fn location_in_document(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    server.data.set_state("locations", &id, body(&bytes)["location"].clone())?;
    ok(json!({}))
}

async fn save_copy(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let copy = items::duplicate(data, &id, request["documentName"].as_str())?;
    ok(json!({ "data": { "documentMetadata": metadata(data, &copy) } }))
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/dss/documents", post(create))
        .route("/dss/documents/create_markdown", post(create_markdown))
        .route("/dss/documents/create_task", post(create_task))
        .route("/dss/documents/create_snippet", post(create_snippet))
        .route("/dss/documents/create_canvas", post(create_canvas))
        .route("/dss/documents/permissions_token/{id}", post(token))
        .route("/dss/documents/{id}", get(get_metadata).patch(edit).delete(trash))
        .route("/dss/documents/{id}/{version}", get(get_version))
        .route("/dss/documents/{id}/copy", post(save_copy))
        .route("/dss/documents/{id}/location_v3", get(location))
        .route("/dss/documents/{id}/permissions", get(permissions))
        .route("/dss/documents/{id}/simple_save", put(simple_save))
        .route(
            "/dss/documents/{id}/views",
            get(|| async { ok(json!({ "users": [] })) }),
        )
        .route(
            "/dss/documents/system_skills",
            get(|| async { ok(json!({ "skills": [] })) }),
        )
        .route("/dss/upload/{id}", put(upload))
        .route("/dss/blob/{id}", get(blob))
        .route("/dss/history", get(|| async { ok(json!({ "data": [] })) }))
        .route("/dss/history/{kind}/{id}", post(viewed).delete(|| async { ok(done()) }))
        .route(
            "/dss/user_document_view_location/{id}",
            post(location_in_document).delete(|| async { ok(json!({})) }),
        )
        .layer(DefaultBodyLimit::max(MAX_UPLOAD))
}
