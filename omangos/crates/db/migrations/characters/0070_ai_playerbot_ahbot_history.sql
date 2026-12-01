-- The standalone server-side AuctionHouseBot's market-memory tables. These back the parts of the C++
-- `ahbot` module that depend on persistent history: history-derived available money, dynamic
-- supply/demand price multipliers, the buy/sell-interval throttles, market-price memory, the per-item
-- answer-count cap, and the negotiation-mail dedup.
--
-- upstream: `theCarlG/playerbots/sql/characters/ai_playerbot_ahbot.sql`
-- (`ahbot_history` / `ahbot_category` / `ahbot_price`). Hand-designed for Postgres with descriptive
-- names and native types rather than transpiled 1:1 from the MySQL DDL (per the schema conventions for
-- the dynamic characters DB).
--
-- `ahbot_history` is intentionally dual-purpose, matching upstream: rows with `won` in
-- (0=expired, 1=player-won, 2=ahbot-won, 3=ahbot-bid) are the actual market-event log, while rows
-- with `won` in (4=buy-delay, 5=sell-delay, 6=mail-sent) are throttle/dedup markers whose `buy_time`
-- holds the next-allowed timestamp and whose (`category`, `item_id`) form the marker key.

CREATE TABLE vanilla.ai_playerbot_ahbot_history (
    id            bigint  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- Unix seconds: the event time for log rows, or the next-allowed time for throttle markers.
    buy_time      bigint  NOT NULL,
    -- Item template entry for event rows; the marker subject id for throttle rows (0 = category-level).
    item_id       integer NOT NULL,
    bid           integer NOT NULL DEFAULT 0,
    buyout        integer NOT NULL DEFAULT 0,
    -- AHBOT_WON_* discriminant (see module note above).
    won           smallint NOT NULL,
    -- Category display name for event rows; the marker namespace ("entry"/"item"/<category>) for markers.
    category      text,
    -- Auction-house pool code (0=Alliance, 1=Horde, 2=Neutral), matching `auction::HouseType::code`.
    auction_house smallint NOT NULL
);

CREATE INDEX ai_playerbot_ahbot_history_won_idx ON vanilla.ai_playerbot_ahbot_history (won);
CREATE INDEX ai_playerbot_ahbot_history_item_idx ON vanilla.ai_playerbot_ahbot_history (item_id);
CREATE INDEX ai_playerbot_ahbot_history_buytime_idx ON vanilla.ai_playerbot_ahbot_history (buy_time);
CREATE INDEX ai_playerbot_ahbot_history_house_idx ON vanilla.ai_playerbot_ahbot_history (auction_house);

-- The rolling per-(category, house) supply multiplier, refreshed on a 4–7 day jitter. upstream:
-- `ahbot_category` + `AhBot::CheckCategoryMultipliers`.
CREATE TABLE vanilla.ai_playerbot_ahbot_category (
    id                bigint  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    category          text    NOT NULL,
    multiplier        double precision NOT NULL,
    max_auction_count integer NOT NULL,
    expire_time       bigint  NOT NULL
);

CREATE INDEX ai_playerbot_ahbot_category_idx
    ON vanilla.ai_playerbot_ahbot_category (category, expire_time);

-- The remembered market price per (item, house): a running average of observed sell/buy prices.
-- upstream: `ahbot_price` + `AhBot::updateMarketPrice` / `PricingStrategy::GetMarketPrice`.
CREATE TABLE vanilla.ai_playerbot_ahbot_price (
    id            bigint  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    item_id       integer NOT NULL,
    price         double precision NOT NULL,
    auction_house smallint NOT NULL
);

CREATE INDEX ai_playerbot_ahbot_price_item_idx
    ON vanilla.ai_playerbot_ahbot_price (item_id, auction_house);
