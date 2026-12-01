-- Exploration-objective quests track whether the trigger fired; timed quests their wall-clock
-- failure deadline (unix seconds, NULL = untimed).
ALTER TABLE vanilla.character_quest
    ADD COLUMN explored boolean NOT NULL DEFAULT false,
    ADD COLUMN fail_at  bigint;
