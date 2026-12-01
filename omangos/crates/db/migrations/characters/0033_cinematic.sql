-- Whether the character has already been shown its race's intro cinematic (the movie that plays
-- once, on the first login of a freshly-created character). 0 = not yet shown, 1 = shown.
-- upstream: the `cinematic` column on the character row (Player::m_cinematic). IF NOT EXISTS keeps
-- it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS cinematic smallint NOT NULL DEFAULT 0;
