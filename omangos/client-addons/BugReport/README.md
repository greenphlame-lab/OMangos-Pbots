# BugReport addon

A one-click in-game bug reporter for the OMaNGOS test realm (client 1.12.1 / build 5875).

## Install

Copy the `BugReport` folder into your WoW install:

```
World of Warcraft/Interface/AddOns/BugReport/
```

so that `Interface/AddOns/BugReport/BugReport.toc` exists. Restart the client (or `/reload` if
already running) and make sure **BugReport** is ticked on the character-select AddOns list.

## Use

- `/bugreport` (or `/br`) toggles the report window.
- Pick a **type** from the dropdown, describe the bug (up to 200 characters), and hit **Submit**.

That's it — you'll see "submitted, thank you!" in chat. You don't need to type your location, quest,
or target: the server attaches all of that automatically from what it already knows about your
character at the moment you submit.

## How it works (for the curious)

A 1.12.1 addon has no network access, so it can't POST to a website. Instead it whispers a compact
report (`OMBUG|v1|<type>|<text>`) to a reserved name the server intercepts. The server consumes the
whisper (so nothing shows in your chat log), harvests your character/map/coordinates/target/quest
context, and stores everything for the team to triage on the portal. Reports are rate-limited to one
every few seconds per account.
