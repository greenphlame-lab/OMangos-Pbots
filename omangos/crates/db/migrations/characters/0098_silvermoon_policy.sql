-- Silvermoon policies: the standing rules a player sets for their own characters in the
-- SilvermoonBrain addon (item rules from the bag window, vendor-trip slots, bag buying, trade goods,
-- rest/flee thresholds, zones, weapon skills, custom rotation). One row per character; `data` is the
-- same `key=value;...` text the addon receives as "SMPOL" (`silvermoon_policy::SilvermoonPolicy`).
--
-- upstream (Silvermoon C++ playerbots fork): strategy/silvermoon/Policies.cpp `Get` / `Save`
-- (`CREATE TABLE IF NOT EXISTS silvermoon_policy (guid, data, updated_at)`).
CREATE TABLE IF NOT EXISTS vanilla.silvermoon_policy (
    guid       bigint      NOT NULL PRIMARY KEY,
    data       text        NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
