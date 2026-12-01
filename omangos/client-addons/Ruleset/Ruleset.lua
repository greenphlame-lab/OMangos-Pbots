-- Aura: shows which permanent ruleset this character is playing under.
--
-- PURELY COSMETIC. Every rule is enforced by the server whether or not this addon is installed.
-- Deleting this addon changes nothing but pixels. Nothing here is ever trusted by the server, and
-- nothing here can change what your character may do.
--
-- Keep the wire format in sync with `plugins/ruleset/src/wire.rs`.

-- The addon-message prefix. Must equal `wire::PREFIX`.
local PREFIX = "OMRULE";
-- The protocol version. Must equal `wire::VERSION`.
local VERSION = "v1";
-- The reserved character name we whisper to reach the server. 1.12's SendAddonMessage has no WHISPER
-- channel, so a solo player cannot addon-message the server any other way: we whisper a name that does
-- not exist and the server consumes the line, so no "no such player" reply is ever shown. This is the
-- same trick the BugReport addon uses.
local SENTINEL = "OMRulesetAddon";

-- Display text per Aura token. An unknown token falls through to the token itself, so a newer server
-- talking to an older addon degrades to something readable rather than blank.
local LABELS = {
    unassigned = "No Aura (unchosen)",
    -- "none" is what the server sends for a settled character carrying no Aura. It is not a buff — it is
    -- the absence of one — so it says so rather than reading like a perk.
    none       = "No Aura",
    boosted    = "XP Boost",
    -- An Aura this build of the addon has never heard of, or one the server has retired. The character is
    -- settled; nothing about it is modified any more.
    unknown    = "Aura (retired)",
};

-- Colours per Aura, so the badge is readable at a glance.
local COLOURS = {
    unassigned = { r = 0.6, g = 0.6, b = 0.6 },
    -- Plain grey, like unchosen: nothing is modified, so nothing should look highlighted.
    none       = { r = 0.6, g = 0.6, b = 0.6 },
    boosted    = { r = 0.3, g = 0.8, b = 1.0 },
    unknown    = { r = 0.6, g = 0.6, b = 0.6 },
};

-- Splits a frame body on `;`. 1.12 Lua has no string.gmatch, so this is the manual loop.
local function SplitFields(text)
    local fields = {};
    local start = 1;
    while true do
        local at = string.find(text, ";", start, true);
        if not at then
            table.insert(fields, string.sub(text, start));
            break;
        end
        table.insert(fields, string.sub(text, start, at - 1));
        start = at + 1;
    end
    return fields;
end

-- Repaints the badge from AuraState.
local function Refresh()
    if not AuraFrameLabel then
        return;
    end
    local token = (AuraState and AuraState.ruleset) or "unassigned";
    local colour = COLOURS[token] or COLOURS.unassigned;
    AuraFrameLabel:SetText(LABELS[token] or token);
    AuraFrameLabel:SetTextColor(colour.r, colour.g, colour.b);
end

-- Says hello, so the server knows an addon is listening. Until this arrives the server pushes us
-- nothing at all, which is what keeps a player *without* the addon from ever receiving addon chatter.
local function Handshake()
    local version = GetAddOnMetadata and GetAddOnMetadata("Ruleset", "Version") or "1.0";
    SendChatMessage(PREFIX .. "\t" .. VERSION .. ";hello;" .. version, "WHISPER", nil, SENTINEL);
end

-- A `state` frame: which Aura this character carries.
local function OnState(fields)
    AuraState = AuraState or {};
    AuraState.ruleset = fields[3] or "unassigned";
    Refresh();
end

function Aura_OnLoad()
    this:RegisterEvent("CHAT_MSG_ADDON");
    this:RegisterEvent("PLAYER_ENTERING_WORLD");
end

function Aura_OnEvent(event)
    if event == "PLAYER_ENTERING_WORLD" then
        Refresh();
        Handshake();
        return;
    end

    if event == "CHAT_MSG_ADDON" then
        if arg1 ~= PREFIX then
            return;
        end
        local fields = SplitFields(arg2 or "");
        -- A frame from a version we do not speak is ignored rather than guessed at.
        if fields[1] ~= VERSION then
            return;
        end
        if fields[2] == "state" then
            OnState(fields);
        end
    end
end

-- `/aura` prints this character's Aura. Purely local: the authoritative answer is the server's
-- `.ruleset`.
SLASH_AURA1 = "/aura";
SlashCmdList["AURA"] = function()
    local token = (AuraState and AuraState.ruleset) or "unassigned";
    DEFAULT_CHAT_FRAME:AddMessage("Aura: " .. (LABELS[token] or token));
    DEFAULT_CHAT_FRAME:AddMessage("(This display is cosmetic; `.ruleset` is the server's own answer.)");
end
