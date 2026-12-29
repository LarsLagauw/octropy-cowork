//! Who is in a space, and the changes people make to that: direct conversations, teams,
//! invitations, removals. A space is a document, so all of this replicates like any other edit.
//!
//! The space document has `members` (peer id to name) and `former` (the same, for those who left or
//! were removed, so that they can still be told).

use anyhow::{Result, anyhow, bail};
use cowork_core::store::{SPACE_KIND, SpaceInfo};
use cowork_core::{SpaceKind, Store};

pub const PERSONAL: &str = "personal";

/// The space of the conversation between two people; the same whichever of them asks.
pub fn direct_id(a: &str, b: &str) -> String {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    format!("dm-{a}-{b}")
}

/// Whether `space` is a sound thing for these two to have in common: never the personal one, and a
/// direct space only for the two it names.
pub(crate) fn fits(space: &SpaceInfo, me: &str, peer: &str) -> bool {
    let id_fits = match space.kind {
        SpaceKind::Personal => false,
        SpaceKind::Direct => space.id == direct_id(me, peer),
        SpaceKind::Team => !space.id.starts_with("dm-"),
    };
    id_fits && space.id != PERSONAL
}

/// Whether everything in `space` goes back and forth between us and `peer`.
pub(crate) fn shared(store: &Store, space: &str, me: &str, peer: &str) -> bool {
    store.space(space).is_some_and(|s| {
        fits(&s, me, peer) && s.members.contains_key(me) && s.members.contains_key(peer)
    })
}

/// Whether one of the two is out of `space` and the other still in, so that the space document, and
/// nothing else, is still worth sending: it is how somebody learns they were removed, and how the
/// others learn that somebody left.
pub(crate) fn farewell(store: &Store, space: &str, me: &str, peer: &str) -> bool {
    let Some(info) = store.space(space).filter(|s| fits(s, me, peer)) else {
        return false;
    };
    let former = |id: &str| {
        store
            .read(space, |doc| doc.get_map("former").get(id).is_some())
            .unwrap_or(false)
    };
    let member = |id: &str| info.members.contains_key(id);
    (member(me) && !member(peer) && former(peer)) || (member(peer) && !member(me) && former(me))
}

/// Creates the conversation with a friend if it is not there yet.
pub fn ensure_direct(store: &Store, me: (&str, &str), friend: (&str, &str)) -> Result<()> {
    let id = direct_id(me.0, friend.0);
    if store.meta(&id).is_none() {
        let members = [me, friend].map(|(id, name)| (id.to_owned(), name.to_owned()));
        store.create_space(&id, "", SpaceKind::Direct, &members)?;
    }
    let chat = format!("{id}-chat");
    if store.meta(&chat).is_none() {
        store.create(&chat, &id, "channel")?;
    }
    Ok(())
}

/// Writes this computer's name where a space has another one for it. Only ever its own: two
/// computers never write over each other.
pub(crate) fn set_own_name(store: &Store, space: &str, me: &str, name: &str) -> Result<()> {
    let stale = store
        .space(space)
        .is_some_and(|s| s.members.get(me).is_some_and(|mine| mine != name));
    if stale {
        store.write(space, |doc| Ok(doc.get_map("members").insert(me, name)?))?;
    }
    Ok(())
}

fn team(store: &Store, id: &str, me: &str) -> Result<SpaceInfo> {
    store
        .space(id)
        .filter(|s| s.kind == SpaceKind::Team && s.members.contains_key(me))
        .ok_or_else(|| anyhow!("you are not in that team"))
}

fn clean(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.len() > 200 {
        bail!("a team needs a name");
    }
    Ok(name)
}

/// The teams this person is in.
pub fn teams(store: &Store, me: &str) -> Vec<SpaceInfo> {
    store
        .of_kind(SPACE_KIND)
        .iter()
        .filter_map(|meta| store.space(&meta.id))
        .filter(|s| s.kind == SpaceKind::Team && s.members.contains_key(me))
        .collect()
}

pub fn create_team(store: &Store, name: &str, members: &[(String, String)]) -> Result<String> {
    let name = clean(name)?;
    let id = uuid::Uuid::new_v4().to_string();
    store.create_space(&id, name, SpaceKind::Team, members)?;
    if let Some((owner, _)) = members.first() {
        store.write(&id, |doc| Ok(doc.get_map("space").insert("owner", owner.as_str())?))?;
    }
    Ok(id)
}

pub fn rename_team(store: &Store, id: &str, me: &str, name: &str) -> Result<()> {
    team(store, id, me)?;
    let name = clean(name)?;
    store.write(id, |doc| Ok(doc.get_map("space").insert("name", name)?))
}

pub fn invite(store: &Store, id: &str, me: &str, peer: &str, name: &str) -> Result<()> {
    team(store, id, me)?;
    store.write(id, |doc| {
        doc.get_map("former").delete(peer)?;
        Ok(doc.get_map("members").insert(peer, name)?)
    })
}

/// Takes `peer` out of a team; `peer` being oneself is leaving it.
pub fn remove_member(store: &Store, id: &str, me: &str, peer: &str) -> Result<()> {
    let space = team(store, id, me)?;
    let name = space
        .members
        .get(peer)
        .ok_or_else(|| anyhow!("they are not in that team"))?;
    store.write(id, |doc| {
        doc.get_map("members").delete(peer)?;
        Ok(doc.get_map("former").insert(peer, name.as_str())?)
    })
}
