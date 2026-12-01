-- Player mail. Upstream keeps an in-memory `Player::m_mail` cache backed by the `mail` (+ `mail_items`)
-- tables; we treat the DB as the source of truth and query it on each mailbox interaction (mail is not
-- latency-sensitive). Vanilla mail carries at most one item, so the attachment is a single nullable
-- `item_guid` column rather than a join table. The attached item stays in `item_instance` (its
-- `owner_guid` is set to the receiver on send) with no `character_inventory` row until the receiver
-- takes it. Guids are the raw `ObjectGuid` low parts (bigint, like the other dynamic tables); times are
-- unix seconds (matching upstream's `time_t`). `checked` holds the `MailCheckMask` flags.
CREATE TABLE IF NOT EXISTS vanilla.mail (
  id            integer  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  message_type  smallint NOT NULL DEFAULT 0,
  stationery    smallint NOT NULL DEFAULT 41,
  sender_guid   bigint   NOT NULL,
  receiver_guid bigint   NOT NULL,
  subject       text     NOT NULL DEFAULT '',
  body          text     NOT NULL DEFAULT '',
  money         integer  NOT NULL DEFAULT 0,
  cod           integer  NOT NULL DEFAULT 0,
  item_guid     integer,
  item_entry    integer,
  checked       integer  NOT NULL DEFAULT 0,
  deliver_time  bigint   NOT NULL,
  expire_time   bigint   NOT NULL
);

CREATE INDEX IF NOT EXISTS mail_receiver_idx ON vanilla.mail (receiver_guid);
