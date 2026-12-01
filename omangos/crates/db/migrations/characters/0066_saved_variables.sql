-- Server-global saved variables: a cross-session, cross-instance key -> value store, the
-- relational equivalent of upstream's `ObjectMgr` saved-variable blob (the SAVE_ID_* string the
-- C++ server persists). Distinct from the per-map `VariableManager` (in-memory worldstate vars):
-- these survive restarts and are shared by every map task. Used by the Stranglethorn Fishing
-- Extravaganza (Riggle Bassbait) to record the once-per-week single winner and the once-per-event
-- announce flag, so the same outcome holds across every instance copy and across restarts.
-- IF NOT EXISTS keeps the migration idempotent on a dev DB that already has the table.
CREATE TABLE IF NOT EXISTS vanilla.saved_variables (
  var_key text PRIMARY KEY,
  value   bigint NOT NULL
);
