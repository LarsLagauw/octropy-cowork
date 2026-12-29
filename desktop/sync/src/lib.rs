//! People and teams: replication of shared spaces between their members ([`start`]) and the HTTP
//! routes for profile, friends and teams ([`router`]).

mod api;
mod blobs;
mod engine;
pub mod spaces;
mod wire;

pub use api::router;
pub use engine::start;
pub use spaces::{PERSONAL, direct_id};

#[cfg(test)]
mod tests;
