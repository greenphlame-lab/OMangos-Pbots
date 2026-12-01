-- Temporary weapon enchant (Rockbiter et al.): the SpellItemEnchantment.dbc id and the unix
-- second it wears off. NULL means unenchanted; both are set together.
ALTER TABLE vanilla.item_instance
    ADD COLUMN temp_enchant_id integer,
    ADD COLUMN temp_enchant_expires_at bigint;
