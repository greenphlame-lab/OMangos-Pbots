//! Host functions that hand back a typed proxy, wrapped so authors never touch the raw bindings.
//!
//! The generated `host::player_by_guid` returns the low-level resource; [`player_by_guid`] wraps it in
//! the [`Player`] proxy, so it composes with everything else an author already writes.

use crate::mangos::scripting::host;
use crate::player::Player;

/// A handle to the online player `guid` on this map, or `None` for anything else — a creature, an
/// object, an offline character, someone on another map.
///
/// # The GM-target convention
///
/// This is how a command acts on somebody other than the caller. The core's own rule for a GM target is
/// "the selection if it is a player, otherwise the issuer", and this composes into exactly that:
///
/// ```ignore
/// // `target` is who the command should act on.
/// let target = player_by_guid(player.selection()).unwrap_or(player);
/// ```
///
/// A creature or an empty selection both yield `None`, so the fallback covers both without the caller
/// having to tell them apart.
///
/// # Lifetime
///
/// The returned handle is owned and valid for the rest of this callback only — the same rule as every
/// other player proxy. It cannot be stored.
#[must_use]
pub fn player_by_guid(guid: u64) -> Option<Player<'static>> {
    // The resource the host hands back is owned by this call, and `Player` borrows it for the callback.
    // Leaking it is deliberate and bounded: the host's resource table is per-dispatch, so the entry is
    // reclaimed when the callback returns regardless of what the guest does with the proxy. Without the
    // leak the proxy could not outlive this function, which would make the `unwrap_or(player)` idiom
    // above impossible to write.
    let resource = host::player_by_guid(guid)?;
    Some(Player::new(Box::leak(Box::new(resource))))
}
