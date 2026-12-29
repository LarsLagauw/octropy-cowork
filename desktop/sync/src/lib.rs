//! People and teams: replication of shared spaces between their members ([`start`]) and the HTTP
//! routes for profile, friends and teams ([`router`]).

mod api;
mod blobs;
mod engine;
pub mod spaces;
pub mod teams;
mod wire;

pub use api::router;

/// Replication, and the joining and meeting that teams need.
pub fn start(ctx: cowork_core::Ctx) {
    teams::start(ctx.clone());
    engine::start(ctx);
}
pub use spaces::{PERSONAL, direct_id};

#[cfg(test)]
mod tests;
