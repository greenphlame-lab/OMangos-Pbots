-- Clears aura rows the reference would never have written. `Player::_SaveAuras` persists only
-- holders passing `SpellAuraHolder::IsSaveToDbHolder`, which rejects passive, channeled and
-- leave-world spells; this port saved channeled and leave-world ones, and a relog would then
-- resurrect an aura that should have died with its channel or its zone change. The server now
-- applies the same gate, so these rows can only be leftovers.
--
-- Passive spells are included for completeness. They matter more than they used to: an item-cast
-- aura is now identified by (spell, cast item), so a restored copy — which carries no item — would
-- sit alongside the copy re-derived from the worn gear at login and double its bonus. No such row
-- is known to exist (this port's passive auras never reached the save path), which is why this
-- migration is expected to delete nothing; it exists so that any that predate the gate cannot
-- silently double a character's stats.
--
-- `spell_template` is world *content*, imported by `dbtool import` rather than by this migrator, so
-- it may not exist yet on a fresh database (the world server runs only the character migrations at
-- boot). The statement is therefore built dynamically — a direct reference would fail to parse
-- before the content import, and a fresh database has nothing to clean anyway.
DO $$
BEGIN
  IF to_regclass('vanilla.spell_template') IS NOT NULL THEN
    EXECUTE $sql$
      DELETE FROM vanilla.character_aura ca
        USING vanilla.spell_template st
        WHERE st.id = ca.spell
          -- SPELL_ATTR_PASSIVE (0x40); SPELL_ATTR_EX_CHANNELED_1 (0x04) | _2 (0x40) = 0x44 on
          -- attributesex, the pair `IsChanneledSpell` tests; AURA_INTERRUPT_FLAG_LEAVE_WORLD
          -- (0x80000). The single-target rule the gate also applies is a spell-store relation, not
          -- a column, so it is left to the runtime gate. upstream: SharedDefines.h / SpellDefines.h.
          AND ((st.attributes & 64) <> 0
            OR (st.attributesex & 68) <> 0
            OR (st.aurainterruptflags & 524288) <> 0)
    $sql$;
  END IF;
END
$$;
