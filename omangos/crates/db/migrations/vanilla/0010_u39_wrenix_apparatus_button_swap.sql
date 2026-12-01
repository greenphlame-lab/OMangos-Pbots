-- upstream bug U39 (docs/porting/UPSTREAM_BUGS.md): Wrenix's Gizmotronic Apparatus (creature 7166,
-- Ratchet) hands out the opposite item from the button pressed.
--
-- Gossip menu 524's two options carry transposed `action_script_id` values: the option labelled
-- "Press the yellow button labeled 'Thieves' Tools.'" points at script 52402, which casts 9977
-- `Conjure E.C.A.C` (creating item 7970), and the option labelled "Press the red button labeled
-- 'E.C.A.C.'" points at script 52401, which casts 9949 `Thieves' Tool Rack Conjure` (creating item
-- 5060). Reported in-game as report 79.
--
-- The scripts and the spells they cast agree with each other and disagree only with the button
-- text, so the fix is on the wiring, not on the scripts: each option is pointed at the script whose
-- conjure matches its own label. Verified present in the upstream classic-db dump, so this is an
-- upstream content defect carried faithfully by the import rather than an import defect.
--
-- Guarded by the current (wrong) value so a re-run, or a future content import that has already
-- corrected the rows upstream, is a no-op rather than a re-transposition.

UPDATE "vanilla"."gossip_menu_option"
   SET "action_script_id" = 52401
 WHERE "menu_id" = 524 AND "id" = 0 AND "action_script_id" = 52402;

UPDATE "vanilla"."gossip_menu_option"
   SET "action_script_id" = 52402
 WHERE "menu_id" = 524 AND "id" = 1 AND "action_script_id" = 52401;
