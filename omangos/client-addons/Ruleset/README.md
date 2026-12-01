# Aura (client addon)

**This addon is purely cosmetic.** Every rule of every Aura is enforced by the server, whether or not
you have it installed. Deleting this addon changes nothing but pixels; installing it gives you no
advantage and no exemption. Nothing it sends is trusted, and nothing it displays is authoritative —
`.ruleset` in chat is the server's own answer.

## What it shows

- A small badge naming your Aura, coloured by track. Drag it anywhere. A character with no Aura reads
  "No Aura" in plain grey, because that *is* the absence of one — nothing about your rates is modified.
- `/aura` — the same answer in chat.

## Installing

Copy the `Ruleset` directory into `Interface/AddOns/` and restart the client (or `/reload`).

## Protocol

Keep this in sync with `plugins/ruleset/src/wire.rs`, which is the authority and has unit tests.

Prefix `OMRULE`, version `v1`, fields separated by `;`. No field may contain a `;` or a `|` — the
server substitutes `?` for one that does, so the field count is always what the parser expects and a
stray `|c` can never be interpreted as a colour escape.

| Direction | Payload |
|---|---|
| server → client | `v1;state;<none\|boosted\|unknown\|unassigned>` |
| client → server | `v1;hello;<addon version>` |

The state frame carried a trailing "one life spent" flag, and there was a `death` frame, while the
Hardcore Auras existed. Both are gone and the version stayed `v1` on purpose: an addon built against the
old shape reads the missing field as absent and simply never shows `FALLEN`, and one built against this
shape ignores a trailing field an older server still sends. A version bump would have blanked the badge
on every client that had not updated, to fix nothing.

### Transport

Server → client is a party-typed line on the addon language, which is what the 1.12 client reliably
surfaces as `CHAT_MSG_ADDON`.

Client → server has no direct route: 1.12's `SendAddonMessage` has no `WHISPER` channel, so a player
who is not in a group cannot addon-message the server at all. This addon therefore **whispers**
`OMRulesetAddon` — a character name that does not exist — with the addon prefix and a tab, exactly as
the BugReport addon does. The server consumes the whisper, so you never see a "no such player" reply.

Until the `hello` arrives the server sends this client nothing, so a player *without* the addon
receives no addon traffic whatsoever.
