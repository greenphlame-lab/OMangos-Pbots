-- OMaNGOS content fix — four vendors whose lists are duplicated between `npc_vendor` and
-- `npc_vendor_template`
--
-- A creature's sale list is the union of its own `npc_vendor` rows and the `npc_vendor_template`
-- its `creature_template.vendortemplateid` names. The two tables are meant to be disjoint; where
-- they are not, the item is added twice and the client draws two identical rows. cmangos's
-- `ObjectMgr::LoadVendors` complains about each colliding pair but keeps both.
--
--   3530  Pyrewood Tailor        / template 201   6 items
--   3532  Pyrewood Leatherworker / template 218   6 items
--   3536  Kris Legace            / template 220   6 items
--   6928  Innkeeper Grosk        / template 1202  12 items
--
-- The first three collide in the base dump with byte-identical rows on both sides (maxcount,
-- incrtime, slot and condition_id all 0), so their `npc_vendor` rows carry nothing the template
-- does not already say. Drop them and let the shared template stand.
--
-- 6928 is the opposite case and needs the opposite fix. Update `4784_WDB-5753_c.6928.sql`
-- rewrote its `npc_vendor` into a complete, explicitly slotted 15-item list — the three
-- condition-gated Love is in the Air items first, then the twelve default innkeeper goods — but
-- left `vendortemplateid` = 1202 pointing at a template holding those same twelve. The update's
-- list is the intended one and the only one carrying the slot ordering, so the stale half is the
-- template pointer. Clearing it keeps all 15 items in the author's order; deleting the
-- `npc_vendor` rows instead would throw that ordering away.
--
-- Neither oracle has this right: cmangos/classic-db is where the collisions are, and vmangos has
-- no `npc_vendor_template` at all so it cannot be carried across. Written self-contained so it
-- can be contributed back to cmangos/classic-db verbatim. See `content-fixes/README.md`.

-- Guarded on the template pointer so a re-run, or a classic-db that has already separated the
-- lists, is a no-op rather than a deletion of a list that has since become the only one.
DELETE `v` FROM `npc_vendor` `v`
  JOIN `creature_template` `t` ON `t`.`entry` = `v`.`entry`
  JOIN `npc_vendor_template` `vt`
    ON `vt`.`entry` = `t`.`vendortemplateid` AND `vt`.`item` = `v`.`item`
 WHERE `v`.`entry` IN (3530, 3532, 3536);

UPDATE `creature_template` SET `vendortemplateid` = 0
 WHERE `entry` = 6928 AND `vendortemplateid` = 1202;
