-- upstream: classic-db/Updates/4833_cls_rework.sql (`db_version` z2830..z2836), carrying the
-- MySQL schema changes cmangos made between classic-db f25ccc94 (the baseline `0001_initial_schema`
-- was transpiled from) and 88add820.
--
-- `dbtool import` COPYs every source column into the same-named target column, so the transpiled
-- `vanilla` schema has to track upstream's `mangos` schema exactly: a column upstream added is a
-- column the COPY has nowhere to put, and a column upstream renamed would otherwise silently keep
-- its pre-rename value from the previous import. Each change below mirrors one upstream statement.
--
-- Every one of these columns is empty/zero in classic-db 88add820, so this migration changes no
-- behaviour today; it is the shape the next content load needs.

-- z2830_01_mangos_icon_name — the 1.12.0 gameobject icon-name string
-- (`GameObjectInfo::IconName`, written into SMSG_GAMEOBJECT_QUERY_RESPONSE by `QueryHandler`).
ALTER TABLE "vanilla"."gameobject_template" ADD COLUMN "iconname" varchar(100) NOT NULL DEFAULT '';

-- z2831_01_mangos_wmogroupgen — the WMO group a spawn resolved into, written by the core's own
-- zone/area cache generator (`ObjectMgr::GenerateZoneAndAreaIds`), not hand-authored content.
ALTER TABLE "vanilla"."creature_zone" ADD COLUMN "wmogroupid" integer DEFAULT 0;
ALTER TABLE "vanilla"."gameobject_zone" ADD COLUMN "wmogroupid" integer DEFAULT 0;

-- z2833_01_mangos_spell_threat_mask — effects this threat entry must NOT apply to
-- (`SpellThreatEntry::CanCauseThreatOnMask`).
ALTER TABLE "vanilla"."spell_threat" ADD COLUMN "inverseeffectmask" bigint DEFAULT 0;

-- z2834_01_mangos_spillover_rename — pure rename, same semantics: bit `i` suppresses reputation
-- spillover for reward faction `i` (`Quest::GetRewFactionFlags`, `Player::RewardReputation`).
ALTER TABLE "vanilla"."quest_template" RENAME COLUMN "reputationspillovermask" TO "rewfactionflags";

-- z2835_01_mangos_pet_spell_lists — `ObjectMgr::LoadPetAutocastInfo`. classic-db ships the table
-- empty at 88add820; the load still needs somewhere to COPY into.
CREATE TABLE "vanilla"."pet_autocast_spell_list" (
    "creatureentry" bigint NOT NULL,
    "spellid" bigint NOT NULL,
    "combatcondition" integer NOT NULL DEFAULT -1,
    "targetid" integer NOT NULL,
    "comments" varchar(255) NOT NULL,
    PRIMARY KEY ("creatureentry", "spellid")
);

-- z2836_01_mangos_cls_rework — the pre-rework damage inputs, kept so upstream can compare the new
-- class-level-stats damage formula against the old one. `Creature::SelectLevel` loads them and
-- throws the result away (the comparison is a commented-out printf), so they are bookkeeping, not
-- content. The rework also lowered `DamageVariance`'s default.
ALTER TABLE "vanilla"."creature_template" ADD COLUMN "damagemultiplierold" real NOT NULL DEFAULT 1;
ALTER TABLE "vanilla"."creature_template" ADD COLUMN "damagevarianceold" real NOT NULL DEFAULT 1;
ALTER TABLE "vanilla"."creature_template_classlevelstats"
    ADD COLUMN "basedamageexp0old" real NOT NULL DEFAULT 0;
ALTER TABLE "vanilla"."creature_template" ALTER COLUMN "damagevariance" SET DEFAULT 0.4;

-- The `db_version` marker column tracks the newest upstream schema revision the dump satisfies; it
-- is renamed forward by every revision rather than added to.
ALTER TABLE "vanilla"."db_version"
    RENAME COLUMN "required_z2829_01_mangos_proc_cooldown" TO "required_z2836_01_mangos_cls_rework";
