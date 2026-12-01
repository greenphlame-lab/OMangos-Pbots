//! The `OMRULE` addon protocol: what the server tells the client addon, and what it hears back.
//!
//! Pure format/parse, so it unit-tests on the host target. The client addon is **cosmetic only** —
//! every rule is enforced server-side whether or not it is installed, so a malformed or absent frame
//! can never change what a character may do.
//!
//! # Transport
//!
//! Server-to-client is a party-typed line on the addon language, which is what the 1.12 client
//! reliably surfaces as `CHAT_MSG_ADDON`.
//!
//! Client-to-server has no direct route: 1.12's client-side `SendAddonMessage` has no WHISPER channel,
//! so an addon with no group cannot address the server at all. It therefore whispers a name that does
//! not exist (`OMRulesetAddon`, by this addon's convention) with the addon language set. The **host**
//! splits `PREFIX` and the body off such a whisper and hands the halves to `on_addon_message`, and this
//! plugin consuming the frame is what stops a "no such player" reply reaching the player — so nothing
//! here needs to know the sentinel name. It lives in the addon's Lua and its README.
//!
//! # Escaping
//!
//! BugReport doubles every `|` to `||` because its payload embeds free player text and
//! `SendChatMessage` rejects a lone `|` as an invalid escape code. This payload carries no free text —
//! only fixed tokens — so it takes the simpler route: a separator that cannot appear in a field, and a
//! formatter that **rejects** any field containing one.
//!
//! `|` is refused in fields too, in *both* directions: a stray `|c` or `|H` in a chat payload is a
//! colour or hyperlink escape the client will act on, which is worse than a mangled field.

/// The addon-message prefix. The client addon registers for exactly this.
pub const PREFIX: &str = "OMRULE";

/// The protocol version. Bumped only on a breaking change; an addon or server seeing a version it does
/// not know ignores the frame rather than guessing at it.
pub const VERSION: &str = "v1";

/// The field separator. Chosen because no field can contain it — see the module docs.
const SEP: char = ';';

/// What a field containing a forbidden character is replaced with.
const SANITISED: &str = "?";

/// The most fields any frame carries, so a hostile client cannot make the parser allocate.
const MAX_FIELDS: usize = 8;

/// Replaces a field that contains a separator or a chat escape character.
///
/// The guard belongs to the **formatter**, not to its callers: this function owns the field count, and a
/// stray separator would shift every later field so the addon read the wrong values. A `|` is refused
/// for a different reason — a `|c` or `|H` reaching the client is a colour or hyperlink escape it will
/// act on, which is worse than a mangled field.
fn sanitise(field: &str) -> String {
    if field.contains(SEP) || field.contains('|') {
        return SANITISED.to_owned();
    }
    field.to_owned()
}

/// Formats the server-to-client state push: which Aura this character is on.
///
/// The frame carried a trailing "one life spent" flag while the permadeath Auras existed. Dropping it
/// needs no version bump in either direction: an addon built against the old shape reads the missing
/// field as absent, and one built against this shape ignores a trailing field an older server still
/// sends. A version bump would have silently blanked the badge on every client that had not updated.
#[must_use]
pub fn state_frame(aura_token: &str) -> String {
    format!("{VERSION}{SEP}state{SEP}{}", sanitise(aura_token))
}

/// What a client sent us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound {
    /// The addon announcing itself, with its own version string. Until this arrives the server sends
    /// the client nothing at all, so a player without the addon receives no addon traffic whatsoever.
    Hello {
        /// The addon's version, for the log.
        version: String,
    },
}

/// Parses a client-to-server frame body, or `None` if it is not ours or not understood.
///
/// `body` is the half after the `PREFIX\t`, which the host has already split off.
#[must_use]
pub fn parse_inbound(body: &str) -> Option<Inbound> {
    let mut fields = body.splitn(MAX_FIELDS, SEP);
    if fields.next()? != VERSION {
        return None;
    }
    match fields.next()? {
        "hello" => Some(Inbound::Hello {
            // A missing version is not a reason to reject the handshake; an addon that only says
            // hello is still an addon.
            version: fields.next().unwrap_or("").to_owned(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state frame is version, kind, Aura — the shape the addon splits on.
    #[test]
    fn a_state_frame_carries_the_aura() {
        assert_eq!(state_frame("boosted"), "v1;state;boosted");
        assert_eq!(state_frame("none"), "v1;state;none");
    }

    /// A field containing the separator is substituted, not emitted — otherwise it would silently
    /// shift every later field by one and the addon would read the wrong values.
    #[test]
    fn a_field_containing_the_separator_is_substituted() {
        let frame = state_frame("bad;token");
        assert_eq!(frame, "v1;state;?");
        assert_eq!(
            frame.split(';').count(),
            3,
            "the field count is preserved, which is what the addon relies on",
        );
    }

    /// A field containing a chat escape character is substituted too: the client would interpret a
    /// `|c` or `|H` rather than printing it.
    #[test]
    fn a_field_containing_a_chat_escape_is_substituted() {
        assert_eq!(state_frame("|cffff0000Red"), "v1;state;?");
    }

    /// The handshake round-trips.
    #[test]
    fn a_hello_parses_with_its_version() {
        assert_eq!(
            parse_inbound("v1;hello;1.0.2"),
            Some(Inbound::Hello {
                version: "1.0.2".to_owned()
            }),
        );
    }

    /// An addon that says hello without a version still handshakes.
    #[test]
    fn a_hello_without_a_version_still_handshakes() {
        assert_eq!(
            parse_inbound("v1;hello"),
            Some(Inbound::Hello {
                version: String::new()
            }),
        );
    }

    /// A frame from a version we do not speak is ignored rather than guessed at.
    #[test]
    fn an_unknown_version_is_rejected() {
        assert_eq!(parse_inbound("v2;hello;1.0.0"), None);
        assert_eq!(parse_inbound("hello"), None);
        assert_eq!(parse_inbound(""), None);
    }

    /// An unknown frame kind is ignored, so a newer addon talking to an older server is inert rather
    /// than broken.
    #[test]
    fn an_unknown_frame_kind_is_ignored() {
        assert_eq!(parse_inbound("v1;subscribe;everything"), None);
    }

    /// A hostile client cannot make the parser split unboundedly.
    #[test]
    fn a_frame_with_absurdly_many_fields_is_bounded() {
        let long = format!("v1;hello;{}", "x;".repeat(10_000));
        // Parses (it is a hello) and does not hang or allocate per field beyond the cap.
        assert!(parse_inbound(&long).is_some());
    }
}
