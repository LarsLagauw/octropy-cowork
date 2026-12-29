//! What the page still asks of upstream's hosted services (mail, forms, routines, CRM, imports)
//! when it starts. Each is answered with "there is none", so nothing of them shows.

use axum::Router;
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::{Shared, ok};

pub fn router() -> Router<Shared> {
    let answer = |value: fn() -> Value| get(move || async move { ok(value()) });
    let none = || json!([]);
    Router::new()
        .route("/email/email/links", answer(|| json!({ "links": [] })))
        .route("/email/email/links/health-check", post(|| async { ok(json!({})) }))
        .route("/auth/link/email/providers", answer(|| json!({ "gmail": false, "imap": false, "outlook": false })))
        // A link's preview would mean fetching the site it names.
        .route("/unfurl/unfurl/bulk", post(|| async { ok(json!({ "responses": [] })) }))
        .route("/dss/forms", answer(none))
        .route("/dss/forms/accessible", answer(none))
        .route("/scheduled-action/scheduled-actions", answer(none))
        .route("/dss/crm/member-access", answer(|| json!({ "allowed": false, "team_id": null })))
        .route("/notification/unsubscribe", answer(none))
        .route("/cognition/import/state", answer(|| json!({ "entities": [], "runs": [] })))
        .route("/cognition/onboarding/prompts", answer(|| json!({ "dismissed": [] })))
        .route("/dss/slack/imports", answer(|| json!({ "jobs": [], "limits": {} })))
}
