-- The remaining charges of a charged item (a triage bandage, a wand-like trinket, a scroll),
-- i.e. `ITEM_FIELD_SPELL_CHARGES`. NULL means "use the template's `spellcharges_1`" — a freshly
-- created item, or one whose charges never moved — which is exactly upstream's rule: `Item::Create`
-- seeds every charge slot from `itemProto->Spells[i].SpellCharges`, and `Item::LoadFromDB` only
-- overrides them when the persisted `charges` column parses into a full slot set. Without this
-- column a partly-spent 20-charge bandage came back from a relog with all 20 charges again.
--
-- The port tracks the ONE slot every 1.12 consumable uses (`item_template.spellcharges_1`, the
-- slot `Spell::TakeCastItem` counts down), so one signed integer replaces upstream's
-- space-separated five-slot string. Negative = expendable (`-1` destroys the item on use, `-20`
-- is a 20-use bandage); positive = a non-consuming charge counter.
--
-- upstream: classic/src/game/Entities/Item.cpp `Item::SaveToDB` / `Item::LoadFromDB`
-- (`item_instance.charges` <-> `ITEM_FIELD_SPELL_CHARGES`)
--
-- IF NOT EXISTS keeps the migration idempotent.
ALTER TABLE vanilla.item_instance
  ADD COLUMN IF NOT EXISTS spell_charges integer;
