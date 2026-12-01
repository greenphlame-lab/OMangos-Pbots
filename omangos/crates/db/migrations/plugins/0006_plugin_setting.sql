-- Operator-editable plugin settings.
--
-- A plugin's behaviour should be tunable without rebuilding a `.wasm`: which options a ruleset offers,
-- which categories a vendor lists, a multiplier, a threshold. Until now the only per-plugin rows were
-- `plugins.kv` (the plugin's own durable state) and the `enabled` flag — all-or-nothing.
--
-- **Deliberately NOT `plugins.kv`.** The two have opposite ownership and opposite lifecycles:
--
--   * `kv` is written by the *plugin* at runtime and read by the plugin. An operator editing it would
--     be corrupting plugin state (a character's chosen ruleset, a death latch).
--   * `plugin_setting` is written by the *operator* and only read by the plugin. A plugin writing it
--     would be overwriting the operator's decision.
--
-- Sharing one table would make each of those a one-typo mistake, and would mean `kv_delete` could wipe
-- a realm's configuration. Two tables make the wrong thing unrepresentable.
--
-- `declared_*` vs `value`: a plugin *declares* its settings during `on-install` — a default, a type, and
-- a line of documentation — and the operator's override, if any, lives in `value`. So:
--
--   * `value IS NULL`  → the plugin's declared default is in force.
--   * `value` set      → the operator has overridden it.
--
-- Keeping them in separate columns is what makes `plugins config list` able to show "3 (default)" vs
-- "6 (set by operator)", and what makes a reset a `SET value = NULL` rather than a delete-and-hope. It
-- also means a re-install that changes a default does not silently discard an operator's override.
--
-- `value_kind` is the declared type, so the host can reject `plugins config set boost.multiplier maybe`
-- at the point the operator types it rather than leaving the plugin to cope with nonsense. Values are
-- stored as text in all cases (one column, no per-type sparseness); the kind says how to read it.
--
-- Rows are keyed to the plugin and cascade with it, exactly like `kv` and `owned_resource`: uninstalling
-- a plugin takes its configuration with it, which is the same bargain as its state.
--
-- Purely additive: a new table. A build that does not read it behaves exactly as before.
CREATE TABLE IF NOT EXISTS plugins.plugin_setting (
    plugin_id      integer     NOT NULL REFERENCES plugins.plugin(id) ON DELETE CASCADE,
    -- The plugin's own key, e.g. `offer.boost` or `vendor.disabled_categories`.
    key            text        NOT NULL,
    -- How to read the text: `bool` | `int` | `string` | `string-list`. The declared type, set at
    -- install; an operator's `set` is validated against it.
    value_kind     text        NOT NULL,
    -- The plugin's declared default, as text. Always present — a declared setting always has one.
    declared_value text        NOT NULL,
    -- One line of operator-facing documentation, from the declaration. What `plugins config list` shows.
    declared_doc   text        NOT NULL DEFAULT '',
    -- The operator's override. NULL means "use `declared_value`".
    value          text,
    -- When the plugin last declared this setting. A setting the current version no longer declares is
    -- stale and can be swept, the same way un-redeclared owned resources are.
    declared_at    timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (plugin_id, key)
);

-- `plugins config list <name>` reads a whole plugin's settings in key order.
CREATE INDEX IF NOT EXISTS plugin_setting_plugin_key_idx
    ON plugins.plugin_setting (plugin_id, key);
