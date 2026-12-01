-- BugReport: a one-click in-game bug reporter for the OMaNGOS test realm.
--
-- A 1.12.1 addon can't reach the web portal (no networking in the Lua sandbox), so it whispers a short
-- typed report to a reserved sentinel name. The world server consumes that whisper (no reply, so there
-- is no visible echo), staples on the character/map/target/quest context it already knows, and stores
-- the report for the staff triage page. Keep the wire format in sync with `world_core::bug_report`.

-- Dropdown categories. The 1-based index is the typecode sent to the server; order and labels must
-- match `world_core::bug_report::category` and the portal's REPORT_TYPES.
BUGREPORT_TYPES = {
    "Quest",
    "Creature / NPC",
    "Item",
    "Spell / Aura",
    "Loot / Vendor / Economy",
    "Movement / Pathing / Nav",
    "Text / Localization",
    "Client crash / UI",
    "Suggestion / Feedback",
    "Instance / Dungeon / Raid",
    "Other",
    -- Appended after "Other" on purpose: the index is the wire typecode, so slotting a new label in
    -- mid-list would make an un-updated client's report arrive under the wrong category.
    "Bot",
};

-- The character name the report is whispered to; the server intercepts it. Must equal
-- `world_core::bug_report::SENTINEL_NAME`.
local BUGREPORT_SENTINEL = "OMBugReport";

function BugReport_OnLoad()
    BugReportFrame.selectedType = 1;
end

-- Populate the dropdown (called by UIDropDownMenu_Initialize; `this` is the dropdown button host).
function BugReportType_Initialize()
    local i;
    for i = 1, table.getn(BUGREPORT_TYPES) do
        local info = {};
        info.text = BUGREPORT_TYPES[i];
        info.value = i;
        info.func = BugReportType_OnClick;
        info.checked = nil;
        UIDropDownMenu_AddButton(info);
    end
end

-- A dropdown entry was chosen (`this` is the clicked button; its ID is the 1-based category index).
function BugReportType_OnClick()
    local id = this:GetID();
    UIDropDownMenu_SetSelectedID(BugReportTypeDropDown, id);
    BugReportFrame.selectedType = id;
end

function BugReport_OnShow()
    UIDropDownMenu_Initialize(BugReportTypeDropDown, BugReportType_Initialize);
    UIDropDownMenu_SetWidth(170, BugReportTypeDropDown);
    UIDropDownMenu_SetSelectedID(BugReportTypeDropDown, BugReportFrame.selectedType or 1);
    -- The dark box comes from the scroll frame's backdrop (the edit box scrolls, so a backdrop on it
    -- would move with the text). Colour it here rather than in an OnLoad, which would clobber the
    -- UIPanelScrollFrameTemplate's own OnLoad that wires up the scrollbar.
    BugReportScrollFrame:SetBackdropColor(0, 0, 0, 0.7);
    BugReportEditBox:SetFocus();
end

function BugReport_Submit()
    local typeId = BugReportFrame.selectedType or 1;
    local text = BugReportEditBox:GetText();
    if not text or text == "" then
        DEFAULT_CHAT_FRAME:AddMessage("|cffff2020Bug Report:|r please describe the bug first.");
        return;
    end

    -- OMBUG|v1|<typecode>|<description> — see `world_core::bug_report::parse`. The description keeps any
    -- pipes (the server's split preserves the remainder).
    --
    -- '|' is the client's chat escape character, so SendChatMessage rejects a lone '|' with "Invalid
    -- escape code in chat message" and never transmits. Double every pipe to '||' (a valid literal-pipe
    -- escape); the server collapses '||' back to '|' before parsing.
    local payload = "OMBUG|v1|" .. typeId .. "|" .. text;
    payload = string.gsub(payload, "|", "||");
    SendChatMessage(payload, "WHISPER", nil, BUGREPORT_SENTINEL);

    DEFAULT_CHAT_FRAME:AddMessage("|cff20ff20Bug Report:|r submitted, thank you!");
    BugReportEditBox:SetText("");
    BugReportFrame:Hide();
end

SLASH_BUGREPORT1 = "/bugreport";
SLASH_BUGREPORT2 = "/br";
SlashCmdList["BUGREPORT"] = function(msg)
    if BugReportFrame:IsVisible() then
        BugReportFrame:Hide();
    else
        BugReportFrame:Show();
    end
end
