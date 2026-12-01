-- Template mail (db-script SCRIPT_COMMAND_SEND_MAIL / quest RewMailTemplateId) carries a
-- MailTemplate.dbc id. The server cannot read the template's localized text (the DBC strings are
-- client-side), so the id is sent over the wire and the client renders the subject/body itself.
-- A 0 means an ordinary mail whose subject/body come from the row.
--
-- `vanilla.mail` is a dynamic character table (created in 0025_mail.sql), so this lives with the
-- other character migrations, not the world-content set. `IF NOT EXISTS` keeps it idempotent for
-- any DB the column was already added to out of band.
ALTER TABLE vanilla.mail
    ADD COLUMN IF NOT EXISTS mail_template_id INTEGER NOT NULL DEFAULT 0;
