-- Current durability of damaged items; NULL means undamaged (full template durability).
ALTER TABLE vanilla.item_instance
    ADD COLUMN durability integer;
