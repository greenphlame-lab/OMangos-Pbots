-- `mail.has_items`: "this mail's attachments already exist", the flag that makes template-mail item
-- generation happen exactly once. It is NOT "this mail currently carries an item" — it stays true
-- after the receiver takes the attachment, and it is set even when a mail template generated
-- *nothing* ("already generated none items for template"). That is the whole point: without it a
-- template mail whose item has been taken is indistinguishable from one whose item was never
-- generated, and the load-time generator would re-mint the reward on every login.
--
-- upstream posts a template mail with `has_items = 0` when the receiver is OFFLINE (its `Loot`
-- needs a `Player*`), and `Player::_LoadMails` then calls `Mail::prepareTemplateItems` at the
-- receiver's next login, which flips this column to 1 inside the same transaction that writes the
-- generated attachment.
--
-- Backfill: every mail written before this column existed already had its attachment generated at
-- send (that was the only path), so a row carrying an item — or any template mail at all — is
-- "generated". Everything else is a plain letter with nothing to generate, and `false` is correct
-- for it either way (`mail_template_id = 0` keeps it out of the generator's query).
--
-- upstream: classic/src/game/Mails/Mail.h `Mail::has_items` / classic/src/game/Mails/Mail.cpp
-- `MailDraft::SendMailTo` (the `has_items` column of its `INSERT INTO mail`) and
-- `Mail::prepareTemplateItems` (`UPDATE mail SET has_items = 1 WHERE id = %u`)
--
-- IF NOT EXISTS keeps the migration idempotent.
ALTER TABLE vanilla.mail
  ADD COLUMN IF NOT EXISTS has_items boolean NOT NULL DEFAULT false;

UPDATE vanilla.mail
   SET has_items = true
 WHERE NOT has_items
   AND (item_guid IS NOT NULL OR mail_template_id <> 0);
