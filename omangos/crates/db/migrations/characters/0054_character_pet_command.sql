-- The pet's command stance (stay/follow) must survive a relog the same way its reaction stance does.
-- Upstream keeps both in the action-bar `abdata` blob; we already give `react_state` its own column, so
-- give the command stance one too. 0 = COMMAND_STAY, 1 = COMMAND_FOLLOW (the default a pet heels at).
-- upstream: classic `Pet::SavePetToDB` / `LoadPetFromDB` (the `abdata` command slot).

ALTER TABLE vanilla.character_pet
  ADD COLUMN IF NOT EXISTS command_state smallint NOT NULL DEFAULT 1;
