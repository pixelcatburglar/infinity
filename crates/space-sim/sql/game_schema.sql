-- Mutable game state (accounts, characters, items...). Idempotent; applied by
-- the server at startup. Static data lives in schema `sde` (sde_typed.sql).

CREATE SCHEMA IF NOT EXISTS game;
-- dao/items/crates: durable direct-list opening receipts.
CREATE TABLE IF NOT EXISTS game.crate_rewards (
    item_id bigint PRIMARY KEY,
    character_id bigint NOT NULL,
    crate_type_id integer NOT NULL,
    destination_location bigint NOT NULL,
    destination_flag integer NOT NULL,
    opened_at bigint NOT NULL,
    acknowledged_at bigint
);
-- dao/items/crates: exact opening responses survive source and reward item deletion.
CREATE TABLE IF NOT EXISTS game.crate_openings (
    character_id bigint NOT NULL,
    session_id bigint NOT NULL,
    call_id bigint NOT NULL,
    source_item_id bigint NOT NULL,
    amount bigint NOT NULL,
    stack_response boolean NOT NULL,
    selected_type_id bigint,
    reward_item_ids bigint[] NOT NULL,
    reward_type_ids bigint[] NOT NULL,
    reward_quantities bigint[] NOT NULL,
    PRIMARY KEY (character_id, session_id, call_id),
    CHECK (cardinality(reward_item_ids) = cardinality(reward_type_ids)
        AND cardinality(reward_item_ids) = cardinality(reward_quantities))
);
-- dao/items/crates: unclaimed special rewards survive consumed source items.
CREATE TABLE IF NOT EXISTS game.crate_special_rewards (
    source_item_id bigint NOT NULL,
    character_id bigint NOT NULL,
    crate_type_id integer NOT NULL,
    destination_location bigint NOT NULL,
    reward_kind text NOT NULL CHECK (reward_kind IN ('fitting', 'skill')),
    reward_id bigint NOT NULL,
    available bigint NOT NULL CHECK (available >= 0),
    claimed bigint NOT NULL DEFAULT 0 CHECK (claimed >= 0),
    opened_at bigint NOT NULL,
    claimed_at bigint,
    PRIMARY KEY (source_item_id, reward_kind, reward_id)
);
-- dao/items/crates: a transport claim cannot spend a later opening's entitlement.
CREATE TABLE IF NOT EXISTS game.crate_special_claims (
    character_id bigint NOT NULL,
    session_id bigint NOT NULL,
    call_id bigint NOT NULL,
    source_item_id bigint NOT NULL,
    reward_kind text NOT NULL CHECK (reward_kind IN ('fitting', 'skill')),
    reward_id bigint NOT NULL,
    claimed_at bigint NOT NULL,
    PRIMARY KEY (character_id, session_id, call_id)
);
-- dao/map_telemetry: immutable typed event receipts and cumulative arrival visits.
-- Event kinds: 1 jump, 2 ship, 3 NPC, 4 pod. Sources: 1 jump occurrence,
-- 2 killmail, 3 NPC occurrence, 4 unpiloted ship.
CREATE SEQUENCE IF NOT EXISTS game.map_occurrence_id_seq;
CREATE TABLE IF NOT EXISTS game.map_events (
    source smallint NOT NULL CHECK (source IN (1, 2, 3, 4)),
    source_id bigint NOT NULL,
    solar_system_id bigint NOT NULL,
    event_time bigint NOT NULL,
    kind smallint NOT NULL CHECK (kind IN (1, 2, 3, 4)),
    PRIMARY KEY (source, source_id),
    CHECK ((source = 1 AND kind = 1) OR (source = 2 AND kind IN (2, 4))
        OR (source = 3 AND kind = 3) OR (source = 4 AND kind = 2))
);
CREATE INDEX IF NOT EXISTS map_events_event_time_idx ON game.map_events (event_time);
CREATE TABLE IF NOT EXISTS game.map_visits (
    character_id bigint NOT NULL,
    solar_system_id bigint NOT NULL,
    last_date_time bigint NOT NULL,
    visits bigint NOT NULL CHECK (visits > 0),
    PRIMARY KEY (character_id, solar_system_id)
);


CREATE TABLE IF NOT EXISTS game.accounts (
    user_id       bigserial PRIMARY KEY,
    user_name     text NOT NULL,
    -- macho.PasswordHash(): SHA-1 chain over UTF-16 password + lower(user name).
    password_hash bytea NOT NULL,
    role          bigint NOT NULL,
    user_type     integer NOT NULL DEFAULT 20,  -- const.userTypePBC
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_login    timestamptz
);
CREATE UNIQUE INDEX IF NOT EXISTS accounts_user_name_idx ON game.accounts (lower(user_name));
-- User IDs in the live game are large; start well clear of NPC/static ID ranges.
SELECT setval('game.accounts_user_id_seq', GREATEST((SELECT last_value FROM game.accounts_user_id_seq), (SELECT max(user_id) FROM game.accounts), 10000000), true);
-- dao/accounts/subscriptions: one durable clone-grade authority per account.
CREATE TABLE IF NOT EXISTS game.account_clone_grades (
    user_id bigint PRIMARY KEY REFERENCES game.accounts(user_id) ON DELETE CASCADE,
    grade smallint NOT NULL CHECK (grade IN (0, 1)),
    omega_until bigint,
    grace_until bigint,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    CHECK (
        (grade = 0 AND omega_until IS NULL AND grace_until IS NULL)
        OR (grade = 1 AND omega_until IS NULL AND grace_until IS NULL)
        OR (grade = 1 AND omega_until IS NOT NULL AND grace_until IS NOT NULL
            AND omega_until > 0 AND grace_until > 0 AND grace_until >= omega_until)
    )
);
CREATE TABLE IF NOT EXISTS game.account_clone_grade_audit (
    audit_id bigserial PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES game.accounts(user_id) ON DELETE CASCADE,
    actor_user_id bigint REFERENCES game.accounts(user_id),
    before_grade smallint NOT NULL,
    after_grade smallint NOT NULL,
    before_omega_until bigint,
    after_omega_until bigint,
    before_grace_until bigint,
    after_grace_until bigint,
    reason text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
-- Existing accounts retain the historical unlimited-Omega policy; this never overwrites rows.
INSERT INTO game.account_clone_grades (user_id, grade)
SELECT user_id, 1 FROM game.accounts
ON CONFLICT (user_id) DO NOTHING;

-- dao/shared_settings: permanent forwardable settings and overview links.
CREATE SEQUENCE IF NOT EXISTS game.shared_setting_links_sq_id_seq
    START 9950000000000 MAXVALUE 9999999999999 NO CYCLE;
CREATE TABLE IF NOT EXISTS game.shared_setting_links (
    sq_id bigint PRIMARY KEY DEFAULT nextval('game.shared_setting_links_sq_id_seq'),
    kind text NOT NULL CHECK (kind IN ('shared', 'overview')),
    setting_type_id integer,
    hash_value text NOT NULL,
    payload text NOT NULL,
    creator_user_id bigint NOT NULL REFERENCES game.accounts(user_id),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((kind = 'shared' AND setting_type_id IN (2, 3) AND setting_type_id IS NOT NULL)
        OR (kind = 'overview' AND setting_type_id IS NULL))
);

CREATE TABLE IF NOT EXISTS game.characters (
    character_id     bigserial PRIMARY KEY,
    user_id          bigint NOT NULL REFERENCES game.accounts,
    name             text NOT NULL,
    race_id          integer NOT NULL,
    bloodline_id     integer NOT NULL,
    gender_id        integer NOT NULL,
    ancestry_id      integer,
    school_id        integer,
    corporation_id   bigint NOT NULL,
    station_id       bigint,
    solar_system_id  bigint,
    constellation_id bigint,
    region_id        bigint,
    balance          numeric(20, 2) NOT NULL DEFAULT 0,
    skill_points     bigint NOT NULL DEFAULT 0,
    -- Marshalled paperdoll appearance / portrait blobs exactly as the client sent them.
    appearance       bytea,
    portrait         bytea,
    created_at       timestamptz NOT NULL DEFAULT now(),
    logoff_at        timestamptz NOT NULL DEFAULT now(),
    deleted          boolean NOT NULL DEFAULT false
);

-- dao/characters/newbie: once-per-character spare rookie kit.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS newbie_bonus_claimed_at bigint;
-- dao/characters/npc_control: persistent per-character NPC target-ignore switch.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS gm_npc_ignored boolean NOT NULL DEFAULT false;

-- dao/characters/biography and rename: persistent public biography and rename grants.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS description text NOT NULL DEFAULT '';
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS rename_chances integer NOT NULL DEFAULT 0
    CHECK (rename_chances >= 0);
-- dao/characters/recustomization: client paperdoll authorization state.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS paperdoll_state integer NOT NULL DEFAULT 0;

-- dao/characters/crimewatch: persistent character safety preference.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS safety_level bigint NOT NULL DEFAULT 2
    CHECK (safety_level BETWEEN 0 AND 2);

-- dao/characters/jump_timers: wall-clock direct-jump deadlines, lazily expired.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS jump_activation_until bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS jump_fatigue_until bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS jump_last_updated bigint NOT NULL DEFAULT 0;

-- dao/skills/alpha_injections: persistent daily Alpha injector cooldowns.
CREATE TABLE IF NOT EXISTS game.character_alpha_injections (
    character_id bigint PRIMARY KEY REFERENCES game.characters ON DELETE CASCADE,
    next_available bigint NOT NULL CHECK (next_available > 0),
    available_notified boolean NOT NULL DEFAULT false
);

-- services/slash.rs / dao/wallets: exact 36-digit character ISK storage.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'game' AND table_name = 'characters' AND column_name = 'balance'
                 AND (data_type <> 'numeric' OR numeric_precision IS DISTINCT FROM 36 OR numeric_scale IS DISTINCT FROM 2)) THEN
        ALTER TABLE game.characters ALTER COLUMN balance TYPE numeric(36, 2);
    END IF;
END $$;
CREATE UNIQUE INDEX IF NOT EXISTS characters_name_idx ON game.characters (lower(name)) WHERE NOT deleted;
CREATE INDEX IF NOT EXISTS characters_user_idx ON game.characters (user_id);
CREATE INDEX IF NOT EXISTS characters_corporation_idx ON game.characters (corporation_id) WHERE NOT deleted;

-- dao/chat_gm_mutes: independent GM restrictions for all chat room types.
CREATE TABLE IF NOT EXISTS game.chat_gm_mutes (
    channel_name text,
    character_id bigint REFERENCES game.characters(character_id),
    expires_at bigint NOT NULL,
    actor_id bigint,
    reason text,
    PRIMARY KEY (channel_name, character_id)
);

-- dao/character_settings: original Python string bytes, including fleet setup YAML.
CREATE TABLE IF NOT EXISTS game.character_settings (
    character_id bigint NOT NULL REFERENCES game.characters(character_id) ON DELETE CASCADE,
    setting_key text NOT NULL,
    value bytea NOT NULL,
    is_unicode boolean NOT NULL DEFAULT false,
    PRIMARY KEY (character_id, setting_key),
    CHECK ((NOT is_unicode AND octet_length(value) <= 102400)
        OR (is_unicode AND octet_length(value) <= 409600))
);

-- dao/chat_channels: durable custom room metadata and access control.
CREATE SEQUENCE IF NOT EXISTS game.chat_channel_id_seq;
CREATE TABLE IF NOT EXISTS game.chat_channels (
    name text PRIMARY KEY,
    category text NOT NULL CHECK (category IN ('player', 'private')),
    display_name text NOT NULL,
    owner_id bigint NOT NULL REFERENCES game.characters(character_id),
    public boolean NOT NULL DEFAULT false,
    motd text NOT NULL DEFAULT '',
    moderated boolean NOT NULL DEFAULT false,
    members_by_default boolean NOT NULL DEFAULT true,
    private_low bigint REFERENCES game.characters(character_id),
    private_high bigint REFERENCES game.characters(character_id),
    CHECK (owner_id > 0),
    CHECK (
        (category = 'player' AND name ~ '^player_[1-9][0-9]*$'
         AND private_low IS NULL AND private_high IS NULL)
        OR
        (category = 'private' AND private_low IS NOT NULL AND private_high IS NOT NULL
         AND private_low > 0 AND private_low < private_high
         AND owner_id IN (private_low, private_high) AND NOT public
         AND name = 'private_' || private_low::text || '_' || private_high::text)
    )
);
-- dao/chat_channels: salted PBKDF2-HMAC-SHA256 room secrets; NULL means no password.
ALTER TABLE game.chat_channels ADD COLUMN IF NOT EXISTS password_hash bytea;
CREATE UNIQUE INDEX IF NOT EXISTS chat_channels_player_display_name_idx
    ON game.chat_channels (lower(display_name)) WHERE category = 'player';
CREATE TABLE IF NOT EXISTS game.chat_channel_members (
    channel_name text NOT NULL REFERENCES game.chat_channels(name) ON DELETE CASCADE,
    character_id bigint NOT NULL REFERENCES game.characters(character_id),
    affiliation text NOT NULL CHECK (affiliation IN ('none', 'member', 'admin', 'outcast')),
    invited boolean NOT NULL DEFAULT false,
    voice text NOT NULL DEFAULT 'default' CHECK (voice IN ('default', 'muted', 'voiced')),
    voice_expires_at bigint CHECK (voice_expires_at IS NULL OR voice_expires_at > 0),
    ban_expires_at bigint CHECK (ban_expires_at IS NULL OR ban_expires_at > 0),
    PRIMARY KEY (channel_name, character_id),
    CHECK (character_id > 0)
);
-- Chat ACL subjects retain identity, never a snapshot of organization members.
ALTER TABLE game.chat_channel_members ADD COLUMN IF NOT EXISTS subject_kind text NOT NULL
    DEFAULT 'character' CHECK (subject_kind IN ('character', 'corporation', 'alliance'));
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema = 'game'
               AND table_name = 'chat_channel_members' AND column_name = 'character_id') THEN
        ALTER TABLE game.chat_channel_members DROP CONSTRAINT chat_channel_members_character_id_fkey;
        ALTER TABLE game.chat_channel_members DROP CONSTRAINT chat_channel_members_pkey;
        ALTER TABLE game.chat_channel_members RENAME COLUMN character_id TO subject_id;
        ALTER TABLE game.chat_channel_members ADD PRIMARY KEY (channel_name, subject_kind, subject_id);
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS chat_channel_members_character_idx
    ON game.chat_channel_members (subject_id, channel_name) WHERE subject_kind = 'character';
-- Special-room MOTDs are metadata only; session authority controls admission.
CREATE TABLE IF NOT EXISTS game.chat_system_motds (
    channel_name text PRIMARY KEY CHECK (channel_name ~ '^(corp|alliance)_[1-9][0-9]*$'),
    motd text NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS game.items (
    item_id     bigserial PRIMARY KEY,
    type_id     integer NOT NULL,
    owner_id    bigint NOT NULL,
    location_id bigint NOT NULL,
    flag_id     integer NOT NULL,
    quantity    bigint NOT NULL DEFAULT 1,
    singleton   boolean NOT NULL DEFAULT false,
    custom_info text,
    name        text
);
CREATE INDEX IF NOT EXISTS items_location_idx ON game.items (location_id, flag_id);
CREATE INDEX IF NOT EXISTS items_owner_idx ON game.items (owner_id);
-- dao/items/ship_assembly: the current assembled hull lifetime. NULL means a
-- packaged item, a nonship, or dead recovery escrow with no assembly
-- authority. A serial is never reused, reset or copied to another row.
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS ship_assembly_id bigint
    CHECK (ship_assembly_id IS NULL OR ship_assembly_id > 0);
CREATE SEQUENCE IF NOT EXISTS game.ship_assembly_id_seq AS bigint MINVALUE 1 NO CYCLE;
CREATE UNIQUE INDEX IF NOT EXISTS items_ship_assembly_idx
    ON game.items (ship_assembly_id) WHERE ship_assembly_id IS NOT NULL;
-- dao/items/ship_assembly/migration: one-time cutover marker. With the marker
-- present, startup validates live/dead invariants instead of repopulating
-- arbitrary NULLs.
CREATE TABLE IF NOT EXISTS game.ship_assembly_cutover_complete (
    singleton boolean PRIMARY KEY CHECK (singleton)
);
-- dao/items/ship_configuration: sharing switches follow the current hull owner.
CREATE TABLE IF NOT EXISTS game.ship_configuration (
    ship_item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    owner_id bigint NOT NULL,
    fleet_hangar_fleet boolean NOT NULL DEFAULT false,
    fleet_hangar_corp boolean NOT NULL DEFAULT false,
    maintenance_fleet boolean NOT NULL DEFAULT false,
    maintenance_corp boolean NOT NULL DEFAULT false
);
-- dao/items/soul_bound: sparse instance identity, independent of permanent type restrictions.
CREATE TABLE IF NOT EXISTS game.item_soul_bindings (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    bound_owner_id bigint NOT NULL REFERENCES game.characters(character_id)
);
CREATE INDEX IF NOT EXISTS item_soul_bindings_owner_idx ON game.item_soul_bindings(bound_owner_id);
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS industry_use_soul_bound boolean NOT NULL DEFAULT false;
-- dao/items/ship_dirt: dirt follows the physical hull across ownership changes.
CREATE TABLE IF NOT EXISTS game.ship_dirt (
    ship_item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    dirt_timestamp bigint NOT NULL
);
-- dao/items/loot_rights: the frozen sharing team of one positioned loot
-- root (wreck or cargo container). rights_owner_id carries no character FK:
-- NPC and dynamically chosen owners are valid. The row dies with its root.
CREATE TABLE IF NOT EXISTS game.loot_rights (
    root_item_id    bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    rights_owner_id bigint NOT NULL,
    corporation_id  bigint,
    fleet_id        bigint,
    abandoned       boolean NOT NULL,
    revision        bigint NOT NULL
);


-- dao/items/ship_kill_counts: player-kill counts follow the physical hull
-- across ownership changes; repackaging removes the row atomically.
CREATE TABLE IF NOT EXISTS game.ship_kill_counts (
    ship_item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    player_kills bigint NOT NULL CHECK (player_kills >= 0)
);

-- dao/items/ship_stance: per-hull stance switch timing in FILETIME; the
-- current stance is the real hidden mode item, so no current column exists.
CREATE TABLE IF NOT EXISTS game.ship_stances (
    ship_id            bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    previous_stance_id bigint,
    switched_at        bigint NOT NULL,
    ready_at           bigint NOT NULL
);


-- Ship SKIN licenses and applications; expiry timestamps use FILETIME.
CREATE TABLE IF NOT EXISTS game.ship_skin_licenses (
    character_id bigint NOT NULL REFERENCES game.characters(character_id) ON DELETE CASCADE,
    skin_id integer NOT NULL,
    expires_at bigint,
    PRIMARY KEY (character_id, skin_id)
);
CREATE INDEX IF NOT EXISTS ship_skin_licenses_expiry_idx
    ON game.ship_skin_licenses (expires_at) WHERE expires_at IS NOT NULL;
CREATE TABLE IF NOT EXISTS game.ship_skin_applications (
    ship_item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    character_id bigint NOT NULL,
    skin_id integer NOT NULL,
    FOREIGN KEY (character_id, skin_id) REFERENCES game.ship_skin_licenses(character_id, skin_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS ship_skin_applications_license_idx
    ON game.ship_skin_applications (character_id, skin_id);
-- dao/items/brain: durable augmentation metadata on installed item rows.
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS brain_slot integer;
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS brain_activated_at bigint;
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS brain_expires_at bigint;
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS brain_effect_ids integer[];
-- Replace the legacy index only when installing custody, not on later startups.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'game' AND table_name = 'items' AND column_name = 'jump_clone_id') THEN
        ALTER TABLE game.items ADD COLUMN jump_clone_id bigint;
        DROP INDEX IF EXISTS game.items_brain_slot_idx;
    END IF;
END $$;
CREATE UNIQUE INDEX IF NOT EXISTS items_brain_slot_idx ON game.items (owner_id, flag_id, brain_slot)
    WHERE location_id = owner_id AND brain_slot IS NOT NULL AND jump_clone_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS items_clone_brain_slot_idx ON game.items (jump_clone_id, brain_slot)
    WHERE jump_clone_id IS NOT NULL;
-- dao/items/dogma: per-item dogma base overrides.
CREATE TABLE IF NOT EXISTS game.item_attributes (
    item_id bigint NOT NULL REFERENCES game.items(item_id) ON DELETE CASCADE,
    attribute_id integer NOT NULL,
    value double precision NOT NULL,
    PRIMARY KEY (item_id, attribute_id)
);
-- dao/items/dogma: FILETIME of the persisted shield charge.
ALTER TABLE game.item_attributes ADD COLUMN IF NOT EXISTS updated_at bigint NOT NULL DEFAULT 0;
-- dao/items/dogma: unlimited cargo-hold mode on the hull capacity override.
ALTER TABLE game.item_attributes ADD COLUMN IF NOT EXISTS cargo_unlimited boolean NOT NULL DEFAULT false;

-- dao/dynamic_items: mutation provenance; consumed inputs intentionally have no foreign keys.
CREATE TABLE IF NOT EXISTS game.dynamic_items (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    source_item_id bigint NOT NULL,
    mutator_item_id bigint NOT NULL,
    source_type_id integer NOT NULL,
    mutator_type_id integer NOT NULL,
    result_type_id integer NOT NULL,
    creator_id bigint NOT NULL,
    created_at bigint NOT NULL
);
-- dao/dynamic_items: copy legacy hull-damage visibility only when first adding the state.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'game' AND table_name = 'dynamic_items' AND column_name = 'mutation_disabled'
    ) THEN
        ALTER TABLE game.dynamic_items ADD COLUMN mutation_disabled boolean;
        UPDATE game.dynamic_items d SET mutation_disabled = EXISTS (
            SELECT 1 FROM game.item_attributes a
            WHERE a.item_id = d.item_id AND a.attribute_id = 3 AND a.value > 0
        );
        UPDATE game.dynamic_items SET mutation_disabled = false WHERE mutation_disabled IS NULL;
        ALTER TABLE game.dynamic_items ALTER COLUMN mutation_disabled SET DEFAULT false;
        ALTER TABLE game.dynamic_items ALTER COLUMN mutation_disabled SET NOT NULL;
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS game.dynamic_item_modifiers (
    item_id bigint NOT NULL REFERENCES game.dynamic_items(item_id) ON DELETE CASCADE,
    attribute_id integer NOT NULL,
    factor double precision NOT NULL,
    PRIMARY KEY (item_id, attribute_id)
);
-- idCheckers.IsPlayerItem: >= 100,000,000; start far above character IDs.
SELECT setval('game.items_item_id_seq', GREATEST((SELECT last_value FROM game.items_item_id_seq), (SELECT max(item_id) FROM game.items), 1000000000000), true);

ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS ship_id bigint;
-- Position of items in space (location_id = solar system).
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS x double precision;
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS y double precision;
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS z double precision;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS free_skill_points bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS home_station_id bigint;
UPDATE game.characters SET home_station_id = station_id WHERE home_station_id IS NULL AND station_id IS NOT NULL;
-- A character's private notes on anything with an info window (charMgr GetNote/SetNote).
CREATE TABLE IF NOT EXISTS game.char_notes (
    char_id bigint NOT NULL,
    item_id bigint NOT NULL,
    note    text NOT NULL,
    PRIMARY KEY (char_id, item_id)
);
-- dao/characters/owner_notes: private notebook entries; labels need not be unique.
CREATE SEQUENCE IF NOT EXISTS game.owner_notes_note_id_seq AS bigint
    START WITH 10300000000000 MINVALUE 10300000000000 MAXVALUE 10349999999999 NO CYCLE;
CREATE TABLE IF NOT EXISTS game.owner_notes (
    note_id bigint PRIMARY KEY DEFAULT nextval('game.owner_notes_note_id_seq'),
    owner_id bigint NOT NULL REFERENCES game.characters(character_id),
    label text NOT NULL,
    note text NOT NULL
);
CREATE INDEX IF NOT EXISTS owner_notes_owner_idx ON game.owner_notes (owner_id, note_id);
-- dao/characters/contacts: independent personal contacts and blocked owners.
CREATE TABLE IF NOT EXISTS game.char_contacts (
    char_id bigint NOT NULL,
    contact_id bigint NOT NULL,
    relationship real NOT NULL,
    in_watchlist boolean NOT NULL,
    label_mask bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (char_id, contact_id)
);
CREATE INDEX IF NOT EXISTS char_contacts_contact_idx ON game.char_contacts (contact_id, char_id);
CREATE TABLE IF NOT EXISTS game.char_blocked (
    char_id bigint NOT NULL,
    owner_id bigint NOT NULL,
    PRIMARY KEY (char_id, owner_id)
);
-- The activities window's auto-popup setting (activityMgr pop state; 0 opens it at login).
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS activities_pop_state integer NOT NULL DEFAULT 1;

CREATE TABLE IF NOT EXISTS game.skills (
    character_id bigint NOT NULL REFERENCES game.characters,
    type_id      integer NOT NULL,
    level        integer NOT NULL,
    skill_points bigint NOT NULL,
    PRIMARY KEY (character_id, type_id)
);
-- Expert-system installation lifecycles (dao/skills/expert_systems).
CREATE TABLE IF NOT EXISTS game.character_expert_systems (
    character_id bigint NOT NULL REFERENCES game.characters ON DELETE CASCADE,
    type_id integer NOT NULL,
    installed_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    PRIMARY KEY (character_id, type_id),
    CHECK (character_id > 0 AND type_id > 0 AND installed_at > 0 AND expires_at > installed_at)
);
CREATE INDEX IF NOT EXISTS character_expert_systems_expiry_idx
    ON game.character_expert_systems (expires_at, character_id);


-- Skill history and authoritative character remaps (dao/skills/history, dao/characters/attributes).
CREATE TABLE IF NOT EXISTS game.skill_history (
    history_id bigserial PRIMARY KEY,
    character_id bigint NOT NULL REFERENCES game.characters ON DELETE CASCADE,
    skill_type_id integer NOT NULL,
    event_type_id integer NOT NULL,
    absolute_points bigint NOT NULL,
    log_date bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS skill_history_character_date_idx ON game.skill_history (character_id, log_date DESC, history_id DESC);
CREATE TABLE IF NOT EXISTS game.character_respec (
    character_id bigint PRIMARY KEY REFERENCES game.characters ON DELETE CASCADE,
    bases integer[],
    free_respecs bigint NOT NULL,
    last_respec_date bigint,
    next_timed_respec bigint
);

-- Active training queue; times are FILETIME (100ns since 1601) like the client's.
CREATE TABLE IF NOT EXISTS game.skill_queue (
    character_id bigint NOT NULL REFERENCES game.characters,
    position     integer NOT NULL,
    type_id      integer NOT NULL,
    to_level     integer NOT NULL,
    start_sp     bigint NOT NULL,
    dest_sp      bigint NOT NULL,
    start_time   bigint,
    end_time     bigint,
    PRIMARY KEY (character_id, position)
);

-- Player character IDs live in the 90,000,000+ range (idCheckers.IsEvePlayerCharacter).
SELECT setval('game.characters_character_id_seq', GREATEST((SELECT last_value FROM game.characters_character_id_seq), (SELECT max(character_id) FROM game.characters), 90000000), true);

-- Regional market. char_id NULL marks the NPC orders seeded at the starter stations
-- (crates/storage/sql/market_seed.sql, and buy orders from them in db.rs); issued NULL means "re-issued today".
CREATE TABLE IF NOT EXISTS game.market_orders (
    order_id         bigserial PRIMARY KEY,
    type_id          integer NOT NULL,
    char_id          bigint,
    station_id       bigint NOT NULL,
    solar_system_id  bigint NOT NULL,
    constellation_id bigint NOT NULL,
    region_id        bigint NOT NULL,
    price            double precision NOT NULL,
    vol_entered      bigint NOT NULL,
    vol_remaining    bigint NOT NULL,
    min_volume       bigint NOT NULL DEFAULT 1,
    bid              boolean NOT NULL,
    range            integer NOT NULL DEFAULT -1,  -- marketutil.const.rangeStation
    duration         integer NOT NULL,             -- days
    issued           bigint                        -- FILETIME
);
CREATE INDEX IF NOT EXISTS market_orders_type_region_idx ON game.market_orders (type_id, region_id);
CREATE INDEX IF NOT EXISTS market_orders_station_idx ON game.market_orders (station_id, type_id);
CREATE INDEX IF NOT EXISTS market_orders_system_idx ON game.market_orders (solar_system_id, type_id);
CREATE INDEX IF NOT EXISTS market_orders_region_idx ON game.market_orders (region_id, type_id);
-- ISK a player's buy order holds for its remaining volume.
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS escrow double precision NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS market_orders_char_idx ON game.market_orders (char_id) WHERE char_id IS NOT NULL;

-- Players' orders once filled, expired (state 2) or cancelled (3): marketHistory's orderState.
CREATE TABLE IF NOT EXISTS game.market_order_history (
    order_id      bigint PRIMARY KEY,
    type_id       integer NOT NULL,
    char_id       bigint NOT NULL,
    station_id    bigint NOT NULL,
    region_id     bigint NOT NULL,
    price         double precision NOT NULL,
    vol_entered   bigint NOT NULL,
    vol_remaining bigint NOT NULL,
    min_volume    bigint NOT NULL,
    bid           boolean NOT NULL,
    range         integer NOT NULL,
    duration      integer NOT NULL,
    issued        bigint NOT NULL,  -- FILETIME
    state         integer NOT NULL,
    closed        bigint NOT NULL   -- FILETIME
);
CREATE INDEX IF NOT EXISTS market_order_history_char_idx ON game.market_order_history (char_id, closed);

-- Corporate market ownership and original sell custody (dao/market).
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS corporation_id bigint;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS wallet_key integer NOT NULL DEFAULT 1000;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS source_location_id bigint;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS source_flag_id integer;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS corporation_id bigint;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS wallet_key integer NOT NULL DEFAULT 1000;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS source_location_id bigint;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS source_flag_id integer;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.market_orders'::regclass AND conname = 'market_orders_ownership_check') THEN
        ALTER TABLE game.market_orders ADD CONSTRAINT market_orders_ownership_check CHECK (
            (corporation_id IS NULL AND wallet_key = 1000 AND source_location_id IS NULL AND source_flag_id IS NULL)
            OR (corporation_id IS NOT NULL AND char_id IS NOT NULL AND wallet_key BETWEEN 1000 AND 1006
                AND ((bid AND source_location_id IS NULL AND source_flag_id IS NULL)
                  OR (NOT bid AND source_location_id IS NOT NULL AND source_flag_id IS NOT NULL))));
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.market_order_history'::regclass AND conname = 'market_order_history_ownership_check') THEN
        ALTER TABLE game.market_order_history ADD CONSTRAINT market_order_history_ownership_check CHECK (
            (corporation_id IS NULL AND wallet_key = 1000 AND source_location_id IS NULL AND source_flag_id IS NULL)
            OR (corporation_id IS NOT NULL AND char_id IS NOT NULL AND wallet_key BETWEEN 1000 AND 1006
                AND ((bid AND source_location_id IS NULL AND source_flag_id IS NULL)
                  OR (NOT bid AND source_location_id IS NOT NULL AND source_flag_id IS NOT NULL))));
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS market_orders_corporation_idx ON game.market_orders (corporation_id, order_id) WHERE corporation_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS market_orders_corporation_wallet_idx ON game.market_orders (corporation_id, wallet_key, order_id) WHERE corporation_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS market_order_history_corporation_idx ON game.market_order_history (corporation_id, closed, order_id) WHERE corporation_id IS NOT NULL;

-- Every fill. An NPC side is the station's owner. Read back as each side's wallet
-- transactions and as the regional price history.
CREATE TABLE IF NOT EXISTS game.market_transactions (
    transaction_id bigserial PRIMARY KEY,
    type_id        integer NOT NULL,
    quantity       bigint NOT NULL,
    price          double precision NOT NULL,
    buyer_id       bigint NOT NULL,
    seller_id      bigint NOT NULL,
    station_id     bigint NOT NULL,
    region_id      bigint NOT NULL,
    date           bigint NOT NULL  -- FILETIME
);
CREATE INDEX IF NOT EXISTS market_transactions_buyer_idx ON game.market_transactions (buyer_id, date);
CREATE INDEX IF NOT EXISTS market_transactions_seller_idx ON game.market_transactions (seller_id, date);
CREATE INDEX IF NOT EXISTS market_transactions_history_idx ON game.market_transactions (region_id, type_id, date);

-- Identity is separate from the canonical character/corporation balance.
CREATE TABLE IF NOT EXISTS game.wallet_accounts (
    account_id bigserial PRIMARY KEY,
    owner_id bigint NOT NULL,
    account_key integer NOT NULL,
    UNIQUE (owner_id, account_key)
);
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS buyer_account_id bigint REFERENCES game.wallet_accounts(account_id);
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS seller_account_id bigint REFERENCES game.wallet_accounts(account_id);
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS order_id bigint;
-- Legacy personal fills are identified only by actual character records, not inferred corporation usage.
-- 1000 is appConst.accountingKeyCash (consts::ACCOUNT_CASH).
INSERT INTO game.wallet_accounts (owner_id, account_key)
SELECT c.character_id, 1000 FROM game.characters c
WHERE EXISTS (SELECT 1 FROM game.market_transactions t WHERE t.buyer_id = c.character_id OR t.seller_id = c.character_id)
ON CONFLICT (owner_id, account_key) DO NOTHING;
UPDATE game.market_transactions t SET buyer_account_id = a.account_id
FROM game.wallet_accounts a JOIN game.characters c ON c.character_id = a.owner_id
WHERE t.buyer_account_id IS NULL AND t.buyer_id = c.character_id AND a.account_key = 1000;
UPDATE game.market_transactions t SET seller_account_id = a.account_id
FROM game.wallet_accounts a JOIN game.characters c ON c.character_id = a.owner_id
WHERE t.seller_account_id IS NULL AND t.seller_id = c.character_id AND a.account_key = 1000;
CREATE INDEX IF NOT EXISTS market_transactions_buyer_account_idx ON game.market_transactions (buyer_account_id, date, transaction_id);
CREATE INDEX IF NOT EXISTS market_transactions_seller_account_idx ON game.market_transactions (seller_account_id, date, transaction_id);

CREATE TABLE IF NOT EXISTS game.wallet_journal (
    journal_id bigserial PRIMARY KEY,
    account_id bigint NOT NULL REFERENCES game.wallet_accounts(account_id),
    actor_id bigint NOT NULL,
    entry_type_id integer NOT NULL,
    owner_id1 bigint NOT NULL,
    owner_id2 bigint NOT NULL,
    reference_id bigint NOT NULL,
    amount numeric(36,2) NOT NULL,
    -- A gross sale row is the before-tax balance; it can exceed the wallet cap by at most one tax amount.
    balance_after numeric(37,2) NOT NULL,
    created_at bigint NOT NULL,
    description text NOT NULL DEFAULT '',
    market_transaction_id bigint REFERENCES game.market_transactions(transaction_id),
    order_id bigint,
    side smallint NOT NULL
);
CREATE INDEX IF NOT EXISTS wallet_journal_account_date_idx ON game.wallet_journal (account_id, created_at DESC, journal_id DESC);
CREATE UNIQUE INDEX IF NOT EXISTS wallet_journal_fill_unique ON game.wallet_journal (market_transaction_id, account_id, entry_type_id, side) WHERE market_transaction_id IS NOT NULL;

-- Contracts (services/contracts.rs). type/status are appConst.conType*/conStatus*; an
-- auction's buyout is its collateral. Times are FILETIMEs (0: not yet).
CREATE TABLE IF NOT EXISTS game.contracts (
    contract_id      bigserial PRIMARY KEY,
    type             integer NOT NULL,
    issuer_id        bigint NOT NULL,
    issuer_corp_id   bigint NOT NULL,
    assignee_id      bigint NOT NULL DEFAULT 0,
    acceptor_id      bigint NOT NULL DEFAULT 0,
    start_station_id bigint NOT NULL,
    end_station_id   bigint NOT NULL DEFAULT 0,
    price            double precision NOT NULL DEFAULT 0,
    reward           double precision NOT NULL DEFAULT 0,
    collateral       double precision NOT NULL DEFAULT 0,
    title            text NOT NULL DEFAULT '',
    description      text NOT NULL DEFAULT '',
    volume           double precision NOT NULL DEFAULT 0,
    num_days         integer NOT NULL DEFAULT 0,
    status           integer NOT NULL DEFAULT 0,
    date_issued      bigint NOT NULL,
    date_expired     bigint NOT NULL,
    date_accepted    bigint NOT NULL DEFAULT 0,
    date_completed   bigint NOT NULL DEFAULT 0,
    -- Courier: the plastic wrap the acceptor carries.
    package_id       bigint
);
CREATE INDEX IF NOT EXISTS contracts_status_idx ON game.contracts (status, type);
CREATE INDEX IF NOT EXISTS contracts_issuer_idx ON game.contracts (issuer_id);
CREATE INDEX IF NOT EXISTS contracts_acceptor_idx ON game.contracts (acceptor_id);
CREATE INDEX IF NOT EXISTS contracts_assignee_idx ON game.contracts (assignee_id);

-- What a contract holds (in_crate: escrowed items, located at -contract_id) and what an
-- item exchange asks for in return (item_id NULL).
CREATE TABLE IF NOT EXISTS game.contract_items (
    contract_id bigint NOT NULL REFERENCES game.contracts,
    item_id     bigint,
    type_id     integer NOT NULL,
    quantity    bigint NOT NULL,
    in_crate    boolean NOT NULL
);
CREATE INDEX IF NOT EXISTS contract_items_contract_idx ON game.contract_items (contract_id);

-- Auction bids; the highest holds its ISK in escrow until outbid or settled.
CREATE TABLE IF NOT EXISTS game.contract_bids (
    bid_id      bigserial PRIMARY KEY,
    contract_id bigint NOT NULL REFERENCES game.contracts,
    bidder_id   bigint NOT NULL,
    amount      double precision NOT NULL,
    date        bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS contract_bids_contract_idx ON game.contract_bids (contract_id, amount DESC);

-- services/contracts: inventorycommon/const.py typePlasticWrap (3468);
-- inventorycommon/util.py:45-48 decodes negative quantity as hundredths of m³.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM game.items i JOIN game.contracts c ON c.package_id = i.item_id
        WHERE i.type_id = 3468 AND i.singleton AND i.quantity >= 0
          AND CASE WHEN c.volume = 'NaN'::double precision OR c.volume < 0
                         OR c.volume > 21474837.0 THEN true
                   ELSE ceil(c.volume * 100.0) > 2147483647 END
    ) THEN
        RAISE EXCEPTION 'invalid or out-of-range legacy plastic wrap contract volume';
    END IF;
    UPDATE game.items i
    SET quantity = -greatest(1, ceil(c.volume * 100.0)::integer)
    FROM game.contracts c
    WHERE c.package_id = i.item_id AND i.type_id = 3468 AND i.singleton AND i.quantity >= 0;

    UPDATE game.items i SET quantity = -1
    WHERE i.type_id = 3468 AND i.singleton AND i.quantity >= 0
      AND NOT EXISTS (SELECT 1 FROM game.contracts c WHERE c.package_id = i.item_id);
END $$;

-- Blueprint research state; a blueprint without a row is ME 0 / TE 0. runs is -1 for an
-- original. Copies are singleton items of quantity -2.
CREATE TABLE IF NOT EXISTS game.blueprints (
    item_id             bigint PRIMARY KEY,
    material_efficiency integer NOT NULL DEFAULT 0,
    time_efficiency     integer NOT NULL DEFAULT 0,
    runs                integer NOT NULL DEFAULT -1
);

-- Industry jobs (services/industry.rs); status is industry.STATUS_*.
CREATE TABLE IF NOT EXISTS game.industry_jobs (
    job_id            bigserial PRIMARY KEY,
    installer_id      bigint NOT NULL,
    owner_id          bigint NOT NULL,
    activity_id       integer NOT NULL,
    blueprint_id      bigint NOT NULL,
    blueprint_type_id integer NOT NULL,
    blueprint_copy    boolean NOT NULL,
    facility_id       bigint NOT NULL,
    solar_system_id   bigint NOT NULL,
    runs              integer NOT NULL,
    licensed_runs     integer NOT NULL DEFAULT 1,
    successful_runs   integer,
    product_type_id   integer,
    optional_type_id  integer,
    cost              double precision NOT NULL,
    probability       double precision NOT NULL DEFAULT 1,
    time_seconds      bigint NOT NULL,
    start_date        bigint NOT NULL,
    end_date          bigint NOT NULL,
    completed_date    bigint,
    completed_by      bigint,
    status            integer NOT NULL
);
CREATE INDEX IF NOT EXISTS industry_jobs_owner_idx ON game.industry_jobs (owner_id, status);
CREATE INDEX IF NOT EXISTS industry_jobs_blueprint_idx ON game.industry_jobs (blueprint_id) WHERE status = 1;
-- Galaxy-wide industry starts (dao/industry/map.rs); covers the 24-hour map aggregate.
CREATE INDEX IF NOT EXISTS industry_jobs_start_date_idx ON game.industry_jobs (start_date, activity_id, solar_system_id);
-- Industry custody (dao/industry.rs). Legacy jobs were personal; flagHangar=4 and accountingKeyCash=1000.
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS input_location_id bigint;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS input_flag_id integer;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS output_location_id bigint;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS output_flag_id integer;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS wallet_owner_id bigint;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS wallet_account_key integer;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS blueprint_location_id bigint;
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS blueprint_flag_id integer;
-- dao/industry: binding inherited by outputs survives installation and restart.
ALTER TABLE game.industry_jobs ADD COLUMN IF NOT EXISTS soul_bound_owner_id bigint REFERENCES game.characters(character_id);
UPDATE game.industry_jobs SET
    input_location_id = COALESCE(input_location_id, facility_id), input_flag_id = COALESCE(input_flag_id, 4),
    output_location_id = COALESCE(output_location_id, facility_id), output_flag_id = COALESCE(output_flag_id, 4),
    wallet_owner_id = COALESCE(wallet_owner_id, owner_id), wallet_account_key = COALESCE(wallet_account_key, 1000),
    blueprint_location_id = COALESCE(blueprint_location_id, facility_id), blueprint_flag_id = COALESCE(blueprint_flag_id, 4)
WHERE owner_id = installer_id AND (input_location_id IS NULL OR input_flag_id IS NULL OR output_location_id IS NULL
    OR output_flag_id IS NULL OR wallet_owner_id IS NULL OR wallet_account_key IS NULL
    OR blueprint_location_id IS NULL OR blueprint_flag_id IS NULL);

-- Crimewatch (services/crimewatch.rs): -10 .. +10.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS security_status double precision NOT NULL DEFAULT 0;

-- Player ships lost; blob is the killBlob the kill report parses (attackers, items).
CREATE TABLE IF NOT EXISTS game.killmails (
    kill_id           bigserial PRIMARY KEY,
    kill_time         bigint NOT NULL,
    solar_system_id   bigint NOT NULL,
    victim_id         bigint NOT NULL,
    victim_corp_id    bigint NOT NULL,
    victim_ship_type  integer NOT NULL,
    damage_taken      double precision NOT NULL,
    final_char_id     bigint,
    final_corp_id     bigint,
    final_ship_type   integer NOT NULL,
    final_weapon_type integer NOT NULL,
    final_damage      double precision NOT NULL,
    final_sec_status  double precision NOT NULL,
    isk_lost          double precision NOT NULL,
    attacker_ids      bigint[] NOT NULL,
    blob              text NOT NULL
);
CREATE INDEX IF NOT EXISTS killmails_victim_idx ON game.killmails (victim_id, kill_id);
CREATE INDEX IF NOT EXISTS killmails_attackers_idx ON game.killmails USING gin (attacker_ids);

-- EVE mail (services/mail.rs): each message once, a status row per sender and recipient
-- (appConst.mailStatusMask* bits, mailLabel* bits plus custom labels from bit 16).
CREATE TABLE IF NOT EXISTS game.mail_messages (
    message_id             bigserial PRIMARY KEY,
    sender_id              bigint NOT NULL,
    to_character_ids       text NOT NULL DEFAULT '',
    to_list_id             bigint,
    to_corp_or_alliance_id bigint,
    title                  text NOT NULL,
    body                   text NOT NULL,
    sent_date              bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS game.mail_status (
    message_id  bigint NOT NULL REFERENCES game.mail_messages,
    char_id     bigint NOT NULL,
    status_mask integer NOT NULL DEFAULT 0,
    label_mask  integer NOT NULL DEFAULT 0,
    PRIMARY KEY (char_id, message_id)
);
CREATE INDEX IF NOT EXISTS mail_status_message_idx ON game.mail_status (message_id);
CREATE TABLE IF NOT EXISTS game.mail_labels (
    char_id  bigint NOT NULL,
    label_id integer NOT NULL,
    name     text NOT NULL,
    color    integer,
    PRIMARY KEY (char_id, label_id)
);

-- Mailing-list metadata, membership and entity access (dao/mailing_lists.rs).
CREATE SEQUENCE IF NOT EXISTS game.mailing_lists_list_id_seq
    START WITH 9900000000000 MAXVALUE 9949999999999 NO CYCLE;
CREATE TABLE IF NOT EXISTS game.mailing_lists (
    list_id bigint PRIMARY KEY DEFAULT nextval('game.mailing_lists_list_id_seq'),
    name_key text NOT NULL,
    display_name text NOT NULL,
    owner_id bigint NOT NULL REFERENCES game.characters(character_id),
    default_access smallint NOT NULL CHECK (default_access IN (0, 1)),
    default_member_access smallint NOT NULL CHECK (default_member_access IN (0, 1)),
    welcome_title text,
    welcome_body text,
    created_at bigint NOT NULL,
    deleted_at bigint,
    CHECK ((welcome_title IS NULL) = (welcome_body IS NULL))
);
-- dao/mailing_lists: exact ISK charge per non-exempt list submission.
ALTER TABLE game.mailing_lists ADD COLUMN IF NOT EXISTS cost numeric(36,2)
    NOT NULL DEFAULT 0 CHECK (cost >= 0);
CREATE UNIQUE INDEX IF NOT EXISTS mailing_lists_active_name_idx
    ON game.mailing_lists (name_key) WHERE deleted_at IS NULL;
CREATE TABLE IF NOT EXISTS game.mailing_list_members (
    list_id bigint NOT NULL REFERENCES game.mailing_lists(list_id),
    character_id bigint NOT NULL REFERENCES game.characters(character_id),
    member_access smallint NOT NULL CHECK (member_access IN (0, 1, 2)),
    joined_at bigint NOT NULL,
    PRIMARY KEY (list_id, character_id)
);
CREATE INDEX IF NOT EXISTS mailing_list_members_character_idx
    ON game.mailing_list_members (character_id, list_id);
-- Entity kinds: 1 character, 2 corporation, 3 alliance.
CREATE TABLE IF NOT EXISTS game.mailing_list_access (
    list_id bigint NOT NULL REFERENCES game.mailing_lists(list_id),
    entity_id bigint NOT NULL,
    entity_kind smallint NOT NULL CHECK (entity_kind IN (1, 2, 3)),
    access smallint NOT NULL CHECK (access IN (0, 1)),
    PRIMARY KEY (list_id, entity_id)
);

-- Notifications; data is the YAML mapping the client's formatter for type_id reads.
CREATE TABLE IF NOT EXISTS game.notifications (
    notification_id bigserial PRIMARY KEY,
    receiver_id     bigint NOT NULL,
    type_id         integer NOT NULL,
    group_id        integer NOT NULL,
    sender_id       bigint NOT NULL,
    created         bigint NOT NULL,
    processed       boolean NOT NULL DEFAULT false,
    data            text NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS notifications_receiver_idx ON game.notifications (receiver_id, notification_id);

-- NPC (agent, corporation, faction) standings toward characters, -10 .. +10.
CREATE TABLE IF NOT EXISTS game.standings (
    char_id  bigint NOT NULL,
    from_id  bigint NOT NULL,
    standing double precision NOT NULL,
    PRIMARY KEY (char_id, from_id)
);

-- Standing change history (services/standings/mutation.rs); the client standings
-- panel reads it newest-first through standingMgr.GetStandingTransactions.
CREATE TABLE IF NOT EXISTS game.standing_history (
    event_id        bigserial PRIMARY KEY,
    char_id         bigint NOT NULL REFERENCES game.characters(character_id) ON DELETE CASCADE,
    from_id         bigint NOT NULL,
    old_standing    double precision NOT NULL,
    new_standing    double precision NOT NULL,
    event_type_id   bigint NOT NULL,
    occurred_at     bigint NOT NULL,
    actor_id        bigint,
    mission_name_id bigint,
    message         text NOT NULL
);
CREATE INDEX IF NOT EXISTS standing_history_char_from_idx ON game.standing_history (char_id, from_id, event_id DESC);

-- Player corporations (services/corps.rs); IDs from 98,000,000 (idCheckers.IsPlayerCorporation).
CREATE TABLE IF NOT EXISTS game.corporations (
    corporation_id bigserial PRIMARY KEY,
    name           text NOT NULL,
    ticker         text NOT NULL,
    description    text NOT NULL DEFAULT '',
    url            text NOT NULL DEFAULT '',
    tax_rate       double precision NOT NULL DEFAULT 0,
    lp_tax_rate    double precision NOT NULL DEFAULT 0,
    ceo_id         bigint,
    creator_id     bigint NOT NULL,
    station_id     bigint NOT NULL,
    is_recruiting  boolean NOT NULL DEFAULT true,
    friendly_fire  boolean NOT NULL DEFAULT false,
    shape1 integer, shape2 integer, shape3 integer,
    color1 integer, color2 integer, color3 integer,
    typeface       integer,
    welcome_mail   text NOT NULL DEFAULT '',
    created        bigint NOT NULL,
    deleted        boolean NOT NULL DEFAULT false
);
CREATE UNIQUE INDEX IF NOT EXISTS corporations_name_idx ON game.corporations (lower(name)) WHERE NOT deleted;
CREATE UNIQUE INDEX IF NOT EXISTS corporations_ticker_idx ON game.corporations (upper(ticker)) WHERE NOT deleted;
-- dao/corporations: match the client's closed player-corporation ID range.
ALTER SEQUENCE game.corporations_corporation_id_seq MAXVALUE 98999999 NO CYCLE;
SELECT setval('game.corporations_corporation_id_seq', GREATEST((SELECT last_value FROM game.corporations_corporation_id_seq), (SELECT max(corporation_id) FROM game.corporations), 98000000), true);
-- NULL marks a legacy corporation whose CEO's abilities have not yet been captured.
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS member_limit bigint CHECK (member_limit >= 0);
-- Corporation mail and friendly-fire settings are read by their existing owners.
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS restrict_corp_mail boolean NOT NULL DEFAULT false;
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS friendly_fire_pending boolean;
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS friendly_fire_change_after bigint;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'corporations_friendly_fire_pending_pair'
                   AND conrelid = 'game.corporations'::regclass) THEN
        ALTER TABLE game.corporations ADD CONSTRAINT corporations_friendly_fire_pending_pair
            CHECK ((friendly_fire_pending IS NULL) = (friendly_fire_change_after IS NULL));
    END IF;
END $$;

-- Medals and recruitment use distinct closed ID ranges.
CREATE SEQUENCE IF NOT EXISTS game.corp_medals_medal_id_seq AS bigint
    START WITH 10100000000000 MINVALUE 10100000000000 MAXVALUE 10149999999999 NO CYCLE;
CREATE SEQUENCE IF NOT EXISTS game.corp_medal_awards_award_id_seq AS bigint
    START WITH 10150000000000 MINVALUE 10150000000000 MAXVALUE 10199999999999 NO CYCLE;
CREATE SEQUENCE IF NOT EXISTS game.corp_recruitment_ads_ad_id_seq AS bigint
    START WITH 10200000000000 MINVALUE 10200000000000 MAXVALUE 10249999999999 NO CYCLE;
CREATE TABLE IF NOT EXISTS game.corp_medals (
    medal_id bigint PRIMARY KEY DEFAULT nextval('game.corp_medals_medal_id_seq'),
    corporation_id bigint NOT NULL,
    creator_id bigint NOT NULL,
    title text NOT NULL,
    description text NOT NULL,
    created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS corp_medals_corporation ON game.corp_medals (corporation_id, created_at, medal_id);
CREATE TABLE IF NOT EXISTS game.corp_medal_graphics (
    medal_id bigint NOT NULL REFERENCES game.corp_medals(medal_id),
    ordinal bigint NOT NULL,
    part bigint NOT NULL CHECK (part IN (1, 2)),
    graphic text NOT NULL,
    color bigint NOT NULL,
    PRIMARY KEY (medal_id, ordinal)
);
CREATE TABLE IF NOT EXISTS game.corp_medal_awards (
    award_id bigint PRIMARY KEY DEFAULT nextval('game.corp_medal_awards_award_id_seq'),
    medal_id bigint NOT NULL REFERENCES game.corp_medals(medal_id),
    recipient_id bigint NOT NULL,
    issuer_id bigint NOT NULL,
    reason text NOT NULL,
    issued_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS corp_medal_awards_medal ON game.corp_medal_awards (medal_id, issued_at, award_id);
CREATE INDEX IF NOT EXISTS corp_medal_awards_recipient ON game.corp_medal_awards (recipient_id, medal_id);
CREATE TABLE IF NOT EXISTS game.corp_medal_visibility (
    medal_id bigint NOT NULL REFERENCES game.corp_medals(medal_id),
    recipient_id bigint NOT NULL,
    status bigint NOT NULL CHECK (status IN (1, 2, 3)),
    PRIMARY KEY (medal_id, recipient_id)
);
CREATE TABLE IF NOT EXISTS game.corp_recruitment_ads (
    ad_id bigint PRIMARY KEY DEFAULT nextval('game.corp_recruitment_ads_ad_id_seq'),
    corporation_id bigint NOT NULL REFERENCES game.corporations(corporation_id),
    creator_id bigint NOT NULL REFERENCES game.characters(character_id),
    title text NOT NULL,
    description text NOT NULL,
    type_mask bigint NOT NULL CHECK (type_mask >= 0),
    lang_mask bigint CHECK (lang_mask >= 0),
    other_mask bigint NOT NULL CHECK (other_mask >= 0),
    hour_mask bigint NOT NULL CHECK (hour_mask BETWEEN 0 AND 16777215),
    min_sp bigint NOT NULL CHECK (min_sp >= 0),
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS corp_recruitment_ads_corp_expiry
    ON game.corp_recruitment_ads (corporation_id, expires_at, ad_id);
CREATE INDEX IF NOT EXISTS corp_recruitment_ads_expiry ON game.corp_recruitment_ads (expires_at, ad_id);
CREATE TABLE IF NOT EXISTS game.corp_recruitment_recruiters (
    ad_id bigint NOT NULL REFERENCES game.corp_recruitment_ads(ad_id) ON DELETE CASCADE,
    character_id bigint NOT NULL REFERENCES game.characters(character_id),
    ordinal bigint NOT NULL,
    PRIMARY KEY (ad_id, character_id),
    UNIQUE (ad_id, ordinal)
);

-- dao/corporations: issued shares, immutable receipts and general vote snapshots.
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS issued_shares bigint CHECK (issued_shares > 0);
CREATE SEQUENCE IF NOT EXISTS game.corp_governance_operation_seq;
CREATE TABLE IF NOT EXISTS game.corp_shares (
    corporation_id bigint NOT NULL REFERENCES game.corporations,
    shareholder_id bigint NOT NULL,
    shares bigint NOT NULL CHECK (shares >= 0),
    PRIMARY KEY (corporation_id, shareholder_id)
);
CREATE TABLE IF NOT EXISTS game.corp_share_transfers (
    operation_id bigint PRIMARY KEY,
    corporation_id bigint NOT NULL REFERENCES game.corporations,
    from_id bigint NOT NULL,
    to_id bigint NOT NULL,
    quantity bigint NOT NULL CHECK (quantity > 0),
    actor_id bigint NOT NULL,
    created bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS game.corp_dividends (
    operation_id bigint PRIMARY KEY,
    corporation_id bigint NOT NULL REFERENCES game.corporations,
    division integer NOT NULL,
    requested double precision NOT NULL,
    distributed numeric(36,2) NOT NULL DEFAULT 0,
    actor_id bigint NOT NULL,
    created bigint NOT NULL
);
-- dao/corporations/dividends: legacy receipts are shareholder payouts.
ALTER TABLE game.corp_dividends ADD COLUMN IF NOT EXISTS pay_shareholders boolean NOT NULL DEFAULT true;
-- shares records the allocation weight: held shares, or one for each member.
CREATE TABLE IF NOT EXISTS game.corp_dividend_recipients (
    operation_id bigint NOT NULL REFERENCES game.corp_dividends,
    holder_id bigint NOT NULL,
    shares bigint NOT NULL CHECK (shares > 0),
    amount numeric(36,2) NOT NULL CHECK (amount >= 0),
    PRIMARY KEY (operation_id, holder_id)
);
CREATE TABLE IF NOT EXISTS game.corp_vote_cases (
    id bigserial PRIMARY KEY,
    corporation_id bigint NOT NULL REFERENCES game.corporations,
    creator_id bigint NOT NULL,
    title text NOT NULL,
    description text NOT NULL,
    starts bigint NOT NULL,
    ends bigint NOT NULL,
    closed_at bigint
);
CREATE TABLE IF NOT EXISTS game.corp_vote_options (
    case_id bigint NOT NULL REFERENCES game.corp_vote_cases,
    option_id integer NOT NULL,
    text text NOT NULL,
    PRIMARY KEY (case_id, option_id)
);
CREATE TABLE IF NOT EXISTS game.corp_vote_snapshot (
    case_id bigint NOT NULL REFERENCES game.corp_vote_cases,
    holder_id bigint NOT NULL,
    shares bigint NOT NULL CHECK (shares > 0),
    PRIMARY KEY (case_id, holder_id)
);
CREATE TABLE IF NOT EXISTS game.corp_vote_ballots (
    case_id bigint NOT NULL,
    character_id bigint NOT NULL,
    option_id integer NOT NULL,
    created bigint NOT NULL,
    PRIMARY KEY (case_id, character_id),
    FOREIGN KEY (case_id, option_id) REFERENCES game.corp_vote_options
);
CREATE TABLE IF NOT EXISTS game.corp_vote_claims (
    case_id bigint NOT NULL,
    holder_id bigint NOT NULL,
    character_id bigint NOT NULL,
    PRIMARY KEY (case_id, holder_id),
    FOREIGN KEY (case_id, holder_id) REFERENCES game.corp_vote_snapshot,
    FOREIGN KEY (case_id, character_id) REFERENCES game.corp_vote_ballots
);

-- dao/corporations/votes: vote types, blueprint reservations and CEO election bookkeeping.
-- Existing rows are general votes; their option parameters stay NULL.
ALTER TABLE game.corp_vote_cases ADD COLUMN IF NOT EXISTS vote_type bigint NOT NULL DEFAULT 4;
ALTER TABLE game.corp_vote_cases ADD COLUMN IF NOT EXISTS reserved_item_id bigint;
ALTER TABLE game.corp_vote_cases ADD COLUMN IF NOT EXISTS previous_ceo_id bigint;
ALTER TABLE game.corp_vote_cases ADD COLUMN IF NOT EXISTS previous_ceo_was_active boolean;
ALTER TABLE game.corp_vote_options ADD COLUMN IF NOT EXISTS parameter bigint;
ALTER TABLE game.corp_vote_options ADD COLUMN IF NOT EXISTS parameter1 bigint;
ALTER TABLE game.corp_vote_options ADD COLUMN IF NOT EXISTS parameter2 bigint;
-- An item is reserved by at most one case at a time; the column clears on release.
CREATE UNIQUE INDEX IF NOT EXISTS corp_vote_cases_reserved_item_idx
    ON game.corp_vote_cases (reserved_item_id) WHERE reserved_item_id IS NOT NULL;
-- Restart seeding: every unclosed case needs a close job at ends.
CREATE INDEX IF NOT EXISTS corp_vote_cases_open_ends_idx
    ON game.corp_vote_cases (ends) WHERE closed_at IS NULL;
-- The corporation's active CEO election case; set only while that election runs.
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS active_ceo_vote_id bigint;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.corporations'::regclass AND conname = 'corporations_active_ceo_vote_fkey') THEN
        ALTER TABLE game.corporations ADD CONSTRAINT corporations_active_ceo_vote_fkey FOREIGN KEY (active_ceo_vote_id) REFERENCES game.corp_vote_cases;
    END IF;
END $$;
-- dao/corporations/sanctions: one decided action per case. Vote type and parameters are
-- read from the immutable case and option rows, never duplicated here.
CREATE TABLE IF NOT EXISTS game.corp_sanctioned_actions (
    case_id bigint PRIMARY KEY REFERENCES game.corp_vote_cases,
    option_id integer NOT NULL,
    expires bigint NOT NULL,
    acted_upon boolean NOT NULL DEFAULT false,
    in_effect boolean NOT NULL DEFAULT false,
    time_acted_upon bigint,
    time_rescinded bigint,
    expired_at bigint,
    FOREIGN KEY (case_id, option_id) REFERENCES game.corp_vote_options
);
-- Restart seeding: unacted, unexpired actions need an expire job at expires.
CREATE INDEX IF NOT EXISTS corp_sanctioned_actions_pending_idx
    ON game.corp_sanctioned_actions (expires) WHERE NOT acted_upon AND expired_at IS NULL;
-- Enacted blueprint lockdowns. The locked item must outlive its lock, so item deletion is
-- restricted rather than cascading.
CREATE TABLE IF NOT EXISTS game.corp_item_locks (
    item_id bigint PRIMARY KEY REFERENCES game.items ON DELETE RESTRICT,
    corporation_id bigint NOT NULL REFERENCES game.corporations,
    station_id bigint NOT NULL,
    case_id bigint NOT NULL UNIQUE REFERENCES game.corp_vote_cases,
    locked_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS corp_item_locks_lookup_idx
    ON game.corp_item_locks (corporation_id, station_id, item_id);
-- A member's corporation roles (appConst.corpRole* mask), the same at every location, the
-- roles they may grant, their titles (game.corp_titles bits) and free-text title.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_roles bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_grantable_roles bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_title_mask bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_title text NOT NULL DEFAULT '';
-- Hangar division 1-7 then wallet division 1-7 names (NULL: the client's defaults).
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS division_names text[];

-- A corporation's titles: title_id is the title's bit in a member's corp_title_mask, and its
-- roles add to the holder's.
CREATE TABLE IF NOT EXISTS game.corp_titles (
    corporation_id   bigint NOT NULL,
    title_id         bigint NOT NULL,
    name             text NOT NULL DEFAULT '',
    roles            bigint NOT NULL DEFAULT 0,
    grantable_roles  bigint NOT NULL DEFAULT 0,
    roles_hq         bigint NOT NULL DEFAULT 0,
    grantable_hq     bigint NOT NULL DEFAULT 0,
    roles_base       bigint NOT NULL DEFAULT 0,
    grantable_base   bigint NOT NULL DEFAULT 0,
    roles_other      bigint NOT NULL DEFAULT 0,
    grantable_other  bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (corporation_id, title_id)
);

-- Scoped corporation roles: the legacy folded local bits retain their historical
-- all-location meaning once; subsequent startups must never widen new grants.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_roles_hq bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_roles_base bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_roles_other bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_grantable_hq bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_grantable_base bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_grantable_other bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_base_id bigint;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_block_roles boolean NOT NULL DEFAULT false;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_roles_removed_at bigint;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_division_id bigint NOT NULL DEFAULT 0;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS corp_squadron_id bigint NOT NULL DEFAULT 0;
-- Real observations only; old selection timestamps cannot distinguish logon from logoff.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS observed_logon_at timestamptz;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS observed_logoff_at timestamptz;
CREATE TABLE IF NOT EXISTS game.corp_role_scope_migration (id boolean PRIMARY KEY DEFAULT true CHECK (id));

-- Durable, post-deployment corporation audit events; no historical backfill.
CREATE TABLE IF NOT EXISTS game.corp_member_events (
    event_id bigserial PRIMARY KEY, character_id bigint NOT NULL, issuer_id bigint NOT NULL,
    corporation_id bigint NOT NULL, event_type_id integer NOT NULL, event_time bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS corp_member_events_lookup_idx ON game.corp_member_events
    (corporation_id, character_id, event_time DESC, event_id DESC);
CREATE TABLE IF NOT EXISTS game.corp_role_history (
    history_id bigserial PRIMARY KEY, character_id bigint NOT NULL,
    corporation_id bigint NOT NULL, issuer_id bigint NOT NULL, change_time bigint NOT NULL,
    old_roles bigint NOT NULL, new_roles bigint NOT NULL, grantable boolean NOT NULL,
    scope smallint NOT NULL
);
CREATE INDEX IF NOT EXISTS corp_role_history_lookup_idx ON game.corp_role_history
    (corporation_id, character_id, change_time DESC, history_id DESC);
-- Durable director kick intent; eligibility is rechecked on every trigger.
CREATE TABLE IF NOT EXISTS game.corp_pending_kicks (
    corporation_id bigint NOT NULL,
    character_id bigint NOT NULL,
    issuer_id bigint NOT NULL,
    requested_at bigint NOT NULL,
    eligible_at bigint,
    reason smallint NOT NULL,
    PRIMARY KEY (corporation_id, character_id)
);
CREATE INDEX IF NOT EXISTS corp_pending_kicks_due_idx
    ON game.corp_pending_kicks (eligible_at) WHERE eligible_at IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS corp_pending_kicks_character_idx
    ON game.corp_pending_kicks (character_id);

-- Applications and invitations (status: appConst.crpApplication*).
CREATE TABLE IF NOT EXISTS game.corp_applications (
    application_id   bigserial PRIMARY KEY,
    corporation_id   bigint NOT NULL,
    character_id     bigint NOT NULL,
    application_text text NOT NULL,
    status           integer NOT NULL,
    created          bigint NOT NULL,
    custom_message   text NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS corp_applications_corp_idx ON game.corp_applications (corporation_id, status);
CREATE INDEX IF NOT EXISTS corp_applications_char_idx ON game.corp_applications (character_id, status);

-- Alliances (services/alliances.rs); IDs from 99,000,000 like the live server's.
CREATE TABLE IF NOT EXISTS game.alliances (
    alliance_id      bigserial PRIMARY KEY,
    name             text NOT NULL,
    short_name       text NOT NULL,
    description      text NOT NULL DEFAULT '',
    url              text NOT NULL DEFAULT '',
    executor_corp_id bigint,
    creator_corp_id  bigint NOT NULL,
    creator_char_id  bigint NOT NULL,
    dictatorial      boolean NOT NULL DEFAULT false,
    created          bigint NOT NULL,
    deleted          boolean NOT NULL DEFAULT false
);
-- Alliance maintenance closure resumes through the existing durable billing scan.
ALTER TABLE game.alliances ADD COLUMN IF NOT EXISTS closing boolean NOT NULL DEFAULT false;
-- Immutable first-invoice membership facts; old alliances establish these at
-- their first maintenance scan, not retroactively at alliance creation.
ALTER TABLE game.alliances ADD COLUMN IF NOT EXISTS billing_baseline_at bigint;
ALTER TABLE game.alliances ADD COLUMN IF NOT EXISTS billing_member_ids bigint[];
ALTER TABLE game.alliances ADD COLUMN IF NOT EXISTS billing_event_floor bigint;
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid='game.alliances'::regclass AND conname='alliances_billing_baseline_complete') THEN
        ALTER TABLE game.alliances ADD CONSTRAINT alliances_billing_baseline_complete CHECK (
            (billing_baseline_at IS NULL AND billing_member_ids IS NULL AND billing_event_floor IS NULL)
            OR (billing_baseline_at IS NOT NULL AND billing_member_ids IS NOT NULL AND billing_event_floor IS NOT NULL AND billing_event_floor >= 0));
    END IF;
END $$;
CREATE UNIQUE INDEX IF NOT EXISTS alliances_name_idx ON game.alliances (lower(name)) WHERE NOT deleted;
CREATE UNIQUE INDEX IF NOT EXISTS alliances_short_name_idx ON game.alliances (upper(short_name)) WHERE NOT deleted;
SELECT setval('game.alliances_alliance_id_seq', GREATEST((SELECT last_value FROM game.alliances_alliance_id_seq), (SELECT max(alliance_id) FROM game.alliances), 99000000), true);
-- A corporation's alliance, since when, and the member corporation it backs as executor.
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS alliance_id bigint;
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS alliance_joined bigint;
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS chosen_executor_id bigint;
CREATE INDEX IF NOT EXISTS corporations_alliance_idx ON game.corporations (alliance_id) WHERE alliance_id IS NOT NULL AND NOT deleted;

-- Alliances a corporation has been in (alliance_id NULL: left), for its alliance history.
CREATE TABLE IF NOT EXISTS game.alliance_history (
    corporation_id bigint NOT NULL,
    alliance_id    bigint,
    start_date     bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS alliance_history_corp_idx ON game.alliance_history (corporation_id, start_date);
-- Legacy employment dates remain untouched. Only new admission-serialized
-- events receive an identity and effective time; no arbitrary legacy ordering.
CREATE SEQUENCE IF NOT EXISTS game.alliance_history_event_seq;
ALTER TABLE game.alliance_history ADD COLUMN IF NOT EXISTS event_id bigint;
ALTER TABLE game.alliance_history ADD COLUMN IF NOT EXISTS effective_at bigint;
CREATE UNIQUE INDEX IF NOT EXISTS alliance_history_event_idx ON game.alliance_history(event_id) WHERE event_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS alliance_history_effective_idx ON game.alliance_history(corporation_id,effective_at,event_id) WHERE event_id IS NOT NULL;
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid='game.alliance_history'::regclass AND conname='alliance_history_event_complete') THEN
        ALTER TABLE game.alliance_history ADD CONSTRAINT alliance_history_event_complete CHECK ((event_id IS NULL) = (effective_at IS NULL));
    END IF;
END $$;

-- A corporation's application to an alliance (state: appConst.allianceApplication*).
CREATE TABLE IF NOT EXISTS game.alliance_applications (
    alliance_id      bigint NOT NULL,
    corporation_id   bigint NOT NULL,
    application_text text NOT NULL DEFAULT '',
    state            integer NOT NULL,
    created          bigint NOT NULL,
    PRIMARY KEY (alliance_id, corporation_id)
);

-- An alliance's declared relationships (appConst.allianceRelationship*) to other owners.
CREATE TABLE IF NOT EXISTS game.alliance_relationships (
    alliance_id  bigint NOT NULL,
    to_id        bigint NOT NULL,
    relationship integer NOT NULL,
    PRIMARY KEY (alliance_id, to_id)
);

-- Corporation offices (services/offices.rs): office_id is the office's item (typeOffice) at
-- the station, which holds the corporation hangar divisions' items (flagCorpSAG1-7).
-- lease_state: 0 active, 1 impounded (inactive with retained contents), 2 released
-- (inactive and empty); the identity row survives every state so the same
-- corporation/station container is reused. Active additionally requires
-- rented_until > request time; an expired Active row is logically inactive until a
-- billing pass materializes it. state_changed_at records the server's last guarded
-- transition; legacy rows backfill to 0 because their real transition time is unknown.
CREATE TABLE IF NOT EXISTS game.offices (
    office_id      bigint PRIMARY KEY,
    corporation_id bigint NOT NULL,
    station_id     bigint NOT NULL,
    rented_until   bigint NOT NULL,
    UNIQUE (corporation_id, station_id)
);
ALTER TABLE game.offices ADD COLUMN IF NOT EXISTS lease_state smallint NOT NULL DEFAULT 0;
ALTER TABLE game.offices ADD COLUMN IF NOT EXISTS state_changed_at bigint NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS offices_lease_idx ON game.offices (lease_state, rented_until);

-- Bills (services/bills.rs): bill_type is appConst.billType*, status appConst.bill*
-- (0 unpaid, 1 paid, 2 cancelled, 4 expired; 3 is the client's billHidden and is
-- never produced here); external_id is what the bill is for (an office for rent).
-- period_start/period_end cover the billed office rental term [due, due+period);
-- settled_at records when payment completed.
CREATE TABLE IF NOT EXISTS game.bills (
    bill_id      bigserial PRIMARY KEY,
    bill_type    integer NOT NULL,
    debtor_id    bigint NOT NULL,
    creditor_id  bigint NOT NULL,
    amount       numeric(20, 2) NOT NULL,
    due          bigint NOT NULL,
    interest     double precision NOT NULL DEFAULT 0,
    external_id  bigint,
    external_id2 bigint,
    status       integer NOT NULL DEFAULT 0,
    created      bigint NOT NULL
);
ALTER TABLE game.bills ADD COLUMN IF NOT EXISTS period_start bigint;
ALTER TABLE game.bills ADD COLUMN IF NOT EXISTS period_end bigint;
ALTER TABLE game.bills ADD COLUMN IF NOT EXISTS settled_at bigint;
-- Exact 36-digit bill amounts, guarded like the wallet migrations.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'game' AND table_name = 'bills' AND column_name = 'amount'
                 AND (data_type <> 'numeric' OR numeric_precision IS DISTINCT FROM 36 OR numeric_scale IS DISTINCT FROM 2)) THEN
        ALTER TABLE game.bills ALTER COLUMN amount TYPE numeric(36, 2);
    END IF;
END $$;
-- Legacy rental bills: an unpaid office rent bill identifies its term only when its
-- office, debtor and station still match the current lease boundary; backfill its
-- period, keep the lowest duplicate bill per (office, debtor, boundary) and cancel
-- the rest. A legacy unpaid rental that cannot prove its office boundary is
-- terminally cancelled; paid history is preserved untouched. The strict boundary
-- policy — payment only while now < period_start — is enforced by settlement and
-- the billing scan, not by these one-time statements.
-- 25920000000000 is the 30-day rental period in FILETIME ticks; 9223346116854775807 is the bigint maximum minus that period, the overflow guard.
UPDATE game.bills b SET status = 2
 WHERE b.bill_type = 2 AND b.status = 0 AND b.period_start IS NULL
   AND NOT EXISTS (SELECT 1 FROM game.offices o
                   WHERE o.office_id = b.external_id AND o.corporation_id = b.debtor_id
                     AND o.station_id = b.external_id2 AND o.rented_until = b.due
                     AND b.due <= 9223346116854775807);
-- Resolve duplicate legacy rows before filling a period: the partial unique
-- index may already exist on a repeated startup.
UPDATE game.bills b SET status = 2
 WHERE b.bill_type = 2 AND b.status = 0 AND b.period_start IS NULL
   AND EXISTS (SELECT 1 FROM game.bills d
               WHERE d.bill_type = b.bill_type AND d.debtor_id = b.debtor_id
                 AND d.external_id = b.external_id AND d.status IN (0, 1)
                 AND ((d.period_start = b.due)
                      OR (d.status = 0 AND d.period_start IS NULL
                          AND d.due = b.due AND d.bill_id < b.bill_id)));
UPDATE game.bills b SET period_start = b.due,
       period_end = b.due + 25920000000000
 WHERE b.bill_type = 2 AND b.status = 0 AND b.period_start IS NULL
   AND EXISTS (SELECT 1 FROM game.offices o
               WHERE o.office_id = b.external_id AND o.corporation_id = b.debtor_id
                 AND o.station_id = b.external_id2 AND o.rented_until = b.due);
UPDATE game.bills b SET status = 2
 WHERE b.bill_type = 2 AND b.status = 0 AND b.period_start IS NOT NULL
   AND b.bill_id <> (SELECT min(d.bill_id) FROM game.bills d
                     WHERE d.bill_type = b.bill_type AND d.debtor_id = b.debtor_id
                       AND d.external_id = b.external_id AND d.period_start = b.period_start
                       AND d.status = 0);
CREATE UNIQUE INDEX IF NOT EXISTS bills_rental_period_idx ON game.bills (bill_type, debtor_id, external_id, period_start)
 WHERE period_start IS NOT NULL AND status IN (0, 1);
-- Alliance periods cannot be recreated after payment, cancellation or expiry.
CREATE UNIQUE INDEX IF NOT EXISTS bills_alliance_period_idx ON game.bills (debtor_id, period_start)
 WHERE bill_type = 5 AND period_start IS NOT NULL;
CREATE INDEX IF NOT EXISTS bills_debtor_idx ON game.bills (debtor_id, status);
CREATE INDEX IF NOT EXISTS bills_creditor_idx ON game.bills (creditor_id, status);
-- Which bill types an owner pays automatically, and from which wallet division.
CREATE TABLE IF NOT EXISTS game.bill_autopay (
    owner_id  bigint NOT NULL,
    bill_type integer NOT NULL,
    enabled   boolean NOT NULL,
    PRIMARY KEY (owner_id, bill_type)
);
ALTER TABLE game.corporations ADD COLUMN IF NOT EXISTS bill_division integer NOT NULL DEFAULT 1000;
ALTER TABLE game.alliances ADD COLUMN IF NOT EXISTS bill_division integer NOT NULL DEFAULT 1000;

-- Corporation wallet divisions (services/corpwallet.rs): account_key 1000-1006.
CREATE TABLE IF NOT EXISTS game.corp_wallets (
    corporation_id bigint NOT NULL,
    account_key    integer NOT NULL,
    balance        numeric(20, 2) NOT NULL DEFAULT 0,
    PRIMARY KEY (corporation_id, account_key)
);

-- services/slash.rs / dao/wallets: exact 36-digit corporation ISK storage.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'game' AND table_name = 'corp_wallets' AND column_name = 'balance'
                 AND (data_type <> 'numeric' OR numeric_precision IS DISTINCT FROM 36 OR numeric_scale IS DISTINCT FROM 2)) THEN
        ALTER TABLE game.corp_wallets ALTER COLUMN balance TYPE numeric(36, 2);
    END IF;
END $$;

-- Corporation and alliance bulletins and contacts (services/orgs.rs).
CREATE TABLE IF NOT EXISTS game.org_bulletins (
    bulletin_id  bigserial PRIMARY KEY,
    owner_id     bigint NOT NULL,
    title        text NOT NULL,
    body         text NOT NULL,
    edit_char_id bigint NOT NULL,
    edit_date    bigint NOT NULL,
    sort_order   integer NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS org_bulletins_owner_idx ON game.org_bulletins (owner_id);
CREATE TABLE IF NOT EXISTS game.org_contacts (
    owner_id        bigint NOT NULL,
    contact_id      bigint NOT NULL,
    relationship_id double precision NOT NULL,
    label_mask      bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (owner_id, contact_id)
);
-- label_id is the label's bit in a contact's label_mask.
-- dao/orgs: label owner_id is a character, corporation or alliance; personal masks
-- live in char_contacts, while corporation/alliance masks live in org_contacts.
CREATE TABLE IF NOT EXISTS game.org_labels (
    owner_id bigint NOT NULL,
    label_id bigint NOT NULL,
    name     text NOT NULL,
    color    integer,
    PRIMARY KEY (owner_id, label_id)
);

-- Corporations a character has joined, and when.
CREATE TABLE IF NOT EXISTS game.employment_history (
    char_id        bigint NOT NULL,
    corporation_id bigint NOT NULL,
    start_date     bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS employment_history_char_idx ON game.employment_history (char_id, start_date);

-- Ship insurance contracts (services/insurance.rs): payout fraction of the insured value.
CREATE TABLE IF NOT EXISTS game.insurance (
    ship_id    bigint PRIMARY KEY,
    owner_id   bigint NOT NULL,
    type_id    integer NOT NULL,
    fraction   double precision NOT NULL,
    start_date bigint NOT NULL,
    end_date   bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS insurance_owner_idx ON game.insurance (owner_id);

-- Jump clones (services/clones.rs): one per station or carrier ship per character.
CREATE TABLE IF NOT EXISTS game.jump_clones (
    clone_id    bigserial PRIMARY KEY,
    owner_id    bigint NOT NULL,
    location_id bigint NOT NULL,
    name        text NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS jump_clones_owner_idx ON game.jump_clones (owner_id);
-- Duplicate legacy clones fail the unique constraint rather than deleting player property.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.jump_clones'::regclass AND conname = 'jump_clones_owner_location_key') THEN
        DROP INDEX IF EXISTS game.jump_clones_owner_location_idx;
        ALTER TABLE game.jump_clones ADD CONSTRAINT jump_clones_owner_location_key UNIQUE (owner_id, location_id) DEFERRABLE INITIALLY IMMEDIATE;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.jump_clones'::regclass AND conname = 'jump_clones_clone_owner_key') THEN
        ALTER TABLE game.jump_clones ADD CONSTRAINT jump_clones_clone_owner_key UNIQUE (clone_id, owner_id);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.items'::regclass AND conname = 'items_jump_clone_owner_fkey') THEN
        ALTER TABLE game.items ADD CONSTRAINT items_jump_clone_owner_fkey FOREIGN KEY (jump_clone_id, owner_id)
            REFERENCES game.jump_clones (clone_id, owner_id) ON DELETE RESTRICT;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.items'::regclass AND conname = 'items_jump_clone_shape_check') THEN
        -- inventorycommon.const.flagImplant
        ALTER TABLE game.items ADD CONSTRAINT items_jump_clone_shape_check CHECK
            (jump_clone_id IS NULL OR (location_id = owner_id AND flag_id = 89 AND quantity = 1 AND singleton AND brain_slot IS NOT NULL));
    END IF;
END $$;
ALTER TABLE game.jump_clones ADD COLUMN IF NOT EXISTS location_kind text NOT NULL DEFAULT 'station';
ALTER TABLE game.jump_clones ADD COLUMN IF NOT EXISTS carrier_ship_id bigint;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.jump_clones'::regclass AND conname = 'jump_clones_location_shape_check') THEN
        -- Ship rows carry their carrier item in both id columns; station rows never carry one.
        ALTER TABLE game.jump_clones ADD CONSTRAINT jump_clones_location_shape_check CHECK
            (location_kind = 'station' AND carrier_ship_id IS NULL
                OR location_kind = 'ship' AND carrier_ship_id IS NOT NULL AND carrier_ship_id = location_id);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.jump_clones'::regclass AND conname = 'jump_clones_carrier_fkey') THEN
        -- Carrier destruction must remove its installed clones explicitly first.
        ALTER TABLE game.jump_clones ADD CONSTRAINT jump_clones_carrier_fkey FOREIGN KEY (carrier_ship_id)
            REFERENCES game.items(item_id) ON DELETE RESTRICT;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS jump_clones_carrier_idx ON game.jump_clones (carrier_ship_id, clone_id) WHERE carrier_ship_id IS NOT NULL;

-- Vat clone arrival receipts (services/clones.rs): recovery evidence for a
-- committed station-to-ship jump whose capsule publication result is unknown.
-- The consumed source capsule and target clone stay historical scalars, so
-- their intentional deletion is never blocked; the row is replaced by the
-- character's next arrival and removed with its new capsule.
CREATE TABLE IF NOT EXISTS game.clone_arrivals (
    character_id      bigint PRIMARY KEY REFERENCES game.characters(character_id) ON DELETE CASCADE,
    capsule_id        bigint NOT NULL REFERENCES game.items(item_id) ON DELETE CASCADE,
    source_capsule_id bigint NOT NULL,
    target_clone_id   bigint NOT NULL,
    carrier_ship_id   bigint NOT NULL,
    solar_system_id   bigint NOT NULL,
    x                 double precision NOT NULL,
    y                 double precision NOT NULL,
    z                 double precision NOT NULL,
    created_at        bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS clone_arrivals_capsule_idx ON game.clone_arrivals (capsule_id);
-- Tactical capsuleer recloner arrivals (dao/characters/clones.rs). A vat row
-- keeps its real target clone and carries no protection; a recloner row keeps
-- no target clone and carries the original absolute deadline, its consumed
-- flag and, only once a first-success transaction committed, the action token.
-- Existing vat rows migrate as 'vat' with no protection. The named CHECK is
-- idempotent so it can be added to an existing database.
ALTER TABLE game.clone_arrivals ADD COLUMN IF NOT EXISTS arrival_kind text NOT NULL DEFAULT 'vat';
ALTER TABLE game.clone_arrivals ALTER COLUMN target_clone_id DROP NOT NULL;
ALTER TABLE game.clone_arrivals ADD COLUMN IF NOT EXISTS protection_until bigint;
ALTER TABLE game.clone_arrivals ADD COLUMN IF NOT EXISTS protection_consumed boolean NOT NULL DEFAULT false;
ALTER TABLE game.clone_arrivals ADD COLUMN IF NOT EXISTS protection_action bigint;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'clone_arrivals_kind_shape_check') THEN
        ALTER TABLE game.clone_arrivals ADD CONSTRAINT clone_arrivals_kind_shape_check CHECK (
            (arrival_kind = 'vat'
                AND target_clone_id IS NOT NULL
                AND protection_until IS NULL
                AND protection_consumed = false
                AND protection_action IS NULL)
            OR (arrival_kind = 'recloner'
                AND target_clone_id IS NULL
                AND protection_until IS NOT NULL
                AND protection_until >= created_at
                AND ((protection_consumed = false AND protection_action IS NULL)
                    OR (protection_consumed = true AND protection_action IS NOT NULL AND protection_action > 0)))
        );
    END IF;
END $$;
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS last_clone_jump bigint;

-- Personal bookmark folders, subfolders and bookmarks (services/bookmarks.rs).
CREATE TABLE IF NOT EXISTS game.bookmark_folders (
    folder_id   bigserial PRIMARY KEY,
    owner_id    bigint NOT NULL,
    name        text NOT NULL,
    description text NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS bookmark_folders_owner_idx ON game.bookmark_folders (owner_id);
CREATE TABLE IF NOT EXISTS game.bookmark_subfolders (
    subfolder_id bigserial PRIMARY KEY,
    folder_id    bigint NOT NULL,
    name         text NOT NULL
);
CREATE TABLE IF NOT EXISTS game.bookmarks (
    bookmark_id  bigserial PRIMARY KEY,
    folder_id    bigint NOT NULL,
    subfolder_id bigint,
    creator_id   bigint NOT NULL,
    item_id      bigint,
    type_id      integer,
    location_id  bigint NOT NULL,  -- solar system
    x double precision NOT NULL, y double precision NOT NULL, z double precision NOT NULL,
    memo         text NOT NULL,
    note         text NOT NULL DEFAULT '',
    created      bigint NOT NULL,
    expiry       bigint
);
CREATE INDEX IF NOT EXISTS bookmarks_folder_idx ON game.bookmarks (folder_id);

-- Shared bookmark access groups and per-character folder subscriptions (dao/bookmarks).
CREATE TABLE IF NOT EXISTS game.access_groups (
    group_id bigserial PRIMARY KEY,
    creator_id bigint NOT NULL,
    name text NOT NULL,
    description text NOT NULL DEFAULT ''
);
-- dao/access_groups: one default group per player corporation; personal creators
-- are outside this range. Preserve conflicting historical rows by refusing migration.
CREATE UNIQUE INDEX IF NOT EXISTS access_groups_corporation_creator_idx
    ON game.access_groups (creator_id) WHERE creator_id BETWEEN 98000000 AND 98999999;
CREATE TABLE IF NOT EXISTS game.access_group_members (
    group_id bigint NOT NULL REFERENCES game.access_groups(group_id) ON DELETE CASCADE,
    member_id bigint NOT NULL,
    membership_type integer NOT NULL CHECK (membership_type BETWEEN 0 AND 3),
    PRIMARY KEY (group_id, member_id)
);
CREATE TABLE IF NOT EXISTS game.access_group_logs (
    log_id bigserial PRIMARY KEY,
    group_id bigint NOT NULL,
    log_date bigint NOT NULL,
    character_id bigint NOT NULL,
    action_id integer NOT NULL,
    owner_id bigint,
    old_text text,
    new_text text,
    old_membership_type integer,
    new_membership_type integer
);
CREATE INDEX IF NOT EXISTS access_group_logs_group_idx ON game.access_group_logs (group_id, log_id);
ALTER TABLE game.bookmark_folders ADD COLUMN IF NOT EXISTS is_personal boolean NOT NULL DEFAULT true;
ALTER TABLE game.bookmark_folders ADD COLUMN IF NOT EXISTS admin_group_id bigint;
ALTER TABLE game.bookmark_folders ADD COLUMN IF NOT EXISTS manage_group_id bigint;
ALTER TABLE game.bookmark_folders ADD COLUMN IF NOT EXISTS use_group_id bigint;
ALTER TABLE game.bookmark_folders ADD COLUMN IF NOT EXISTS view_group_id bigint;
ALTER TABLE game.bookmark_subfolders ADD COLUMN IF NOT EXISTS creator_id bigint;
UPDATE game.bookmark_subfolders AS s SET creator_id = f.owner_id
    FROM game.bookmark_folders AS f WHERE s.folder_id = f.folder_id AND s.creator_id IS NULL;
CREATE TABLE IF NOT EXISTS game.bookmark_known_folders (
    character_id bigint NOT NULL,
    folder_id bigint NOT NULL REFERENCES game.bookmark_folders(folder_id) ON DELETE CASCADE,
    is_active boolean NOT NULL,
    PRIMARY KEY (character_id, folder_id)
);
CREATE INDEX IF NOT EXISTS bookmark_known_folders_folder_idx ON game.bookmark_known_folders (folder_id);
CREATE TABLE IF NOT EXISTS game.bookmark_migrations (name text PRIMARY KEY);
WITH migration AS (
    INSERT INTO game.bookmark_migrations (name) VALUES ('personal_known_folders')
    ON CONFLICT DO NOTHING RETURNING name
)
INSERT INTO game.bookmark_known_folders (character_id, folder_id, is_active)
SELECT f.owner_id, f.folder_id, true FROM game.bookmark_folders AS f CROSS JOIN migration
WHERE f.is_personal
ON CONFLICT (character_id, folder_id) DO NOTHING;

-- Calendar events (services/calendar.rs): owned by a character or a player corporation.
CREATE TABLE IF NOT EXISTS game.calendar_events (
    event_id    bigserial PRIMARY KEY,
    owner_id    bigint NOT NULL,
    creator_id  bigint NOT NULL,
    event_date  bigint NOT NULL,  -- FILETIME
    duration    integer NOT NULL DEFAULT 0,
    title       text NOT NULL,
    description text NOT NULL DEFAULT '',
    importance  integer NOT NULL DEFAULT 0,
    modified    bigint NOT NULL,
    deleted     boolean NOT NULL DEFAULT false
);
CREATE INDEX IF NOT EXISTS calendar_events_owner_idx ON game.calendar_events (owner_id, event_date);
CREATE TABLE IF NOT EXISTS game.calendar_responses (
    event_id bigint NOT NULL,
    char_id  bigint NOT NULL,
    status   integer NOT NULL,  -- appConst.eventResponse*
    PRIMARY KEY (event_id, char_id)
);
CREATE INDEX IF NOT EXISTS calendar_responses_char_idx ON game.calendar_responses (char_id);

-- Loyalty points per owner (character or corporation) and issuing NPC corporation.
CREATE TABLE IF NOT EXISTS game.lp_balances (
    char_id bigint NOT NULL,
    corp_id bigint NOT NULL,
    amount  bigint NOT NULL,
    PRIMARY KEY (char_id, corp_id)
);

-- LP store catalogue (dao::sde::lp_offers); requirements retain their JSON array order.
CREATE TABLE IF NOT EXISTS game.lp_offers (
    corporation_id bigint NOT NULL,
    offer_id bigint NOT NULL,
    type_id integer NOT NULL CHECK (type_id > 0),
    quantity integer NOT NULL CHECK (quantity > 0),
    lp_cost bigint NOT NULL CHECK (lp_cost >= 0),
    isk_cost bigint NOT NULL CHECK (isk_cost >= 0),
    ak_cost bigint NOT NULL CHECK (ak_cost >= 0),
    required_items jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(required_items) = 'array'),
    PRIMARY KEY (corporation_id, offer_id)
);

-- Personal and corporation skill plans (public gateway eve_public.character.skill.plan
-- and eve_public.corporation.skill.plan).
CREATE TABLE IF NOT EXISTS game.skill_plans (
    plan_id      bytea PRIMARY KEY,         -- 16-byte UUID
    character_id bigint NOT NULL REFERENCES game.characters,
    name         text NOT NULL DEFAULT '',
    description  text NOT NULL DEFAULT '',
    -- Requirements in plan order: skill_ids[i] to levels[i].
    skill_ids    integer[] NOT NULL DEFAULT '{}',
    levels       integer[] NOT NULL DEFAULT '{}',
    active       boolean NOT NULL DEFAULT false,
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS skill_plans_character_idx ON game.skill_plans (character_id);

-- Corporation plans share the table: exactly one owner, and a corporation row carries
-- the 16-byte career-path category (all-zero bytes mean "no category"). Definitions
-- stay with a deleted corporation; visibility is a service concern.
ALTER TABLE game.skill_plans ADD COLUMN IF NOT EXISTS corporation_id bigint REFERENCES game.corporations;
ALTER TABLE game.skill_plans ADD COLUMN IF NOT EXISTS category_id bytea;
ALTER TABLE game.skill_plans ALTER COLUMN character_id DROP NOT NULL;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.skill_plans'::regclass AND conname = 'skill_plans_owner_check') THEN
        ALTER TABLE game.skill_plans ADD CONSTRAINT skill_plans_owner_check CHECK (
            (character_id IS NULL) <> (corporation_id IS NULL)
            AND (corporation_id IS NULL) = (category_id IS NULL)
            AND (category_id IS NULL OR octet_length(category_id) = 16)
        );
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS skill_plans_corporation_idx ON game.skill_plans (corporation_id) WHERE corporation_id IS NOT NULL;

-- The client's Python 2 UCS2 ABI counts UTF-16 units; supplementary code points use two.
CREATE OR REPLACE FUNCTION game.skill_plan_text_units(text) RETURNS integer
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
AS $$ SELECT char_length($1) + regexp_count($1 COLLATE "C", U&'[\+010000-\+10FFFF]') $$;

-- Personal milestone definitions, viewer snapshots and active tracking.
DO $$
DECLARE bad record;
BEGIN
    SELECT plan_id, character_id, corporation_id INTO bad FROM game.skill_plans
    WHERE octet_length(plan_id) <> 16 OR plan_id = decode(repeat('00', 16), 'hex')
       OR cardinality(skill_ids) <> cardinality(levels)
       OR cardinality(skill_ids) > 150
       OR game.skill_plan_text_units(name) > 50 OR game.skill_plan_text_units(description) > 1000
       OR coalesce(array_ndims(skill_ids), 1) <> 1 OR coalesce(array_ndims(levels), 1) <> 1
       OR CASE WHEN coalesce(array_ndims(skill_ids), 1) = 1 THEN array_position(skill_ids, NULL) IS NOT NULL ELSE false END
       OR CASE WHEN coalesce(array_ndims(levels), 1) = 1 THEN array_position(levels, NULL) IS NOT NULL ELSE false END
       OR EXISTS (SELECT 1 FROM unnest(skill_ids) AS s WHERE s <= 0)
       OR EXISTS (SELECT 1 FROM unnest(levels) AS l WHERE l < 0 OR l > 5)
    LIMIT 1;
    IF FOUND THEN
        RAISE EXCEPTION 'invalid skill plan %, owner %', encode(bad.plan_id, 'hex'), coalesce(bad.character_id::text, 'corporation ' || bad.corporation_id::text);
    END IF;
END $$;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.skill_plans'::regclass AND conname = 'skill_plans_shape_check') THEN
        ALTER TABLE game.skill_plans ADD CONSTRAINT skill_plans_shape_check CHECK (
            octet_length(plan_id) = 16 AND plan_id <> decode(repeat('00', 16), 'hex')
            AND cardinality(skill_ids) = cardinality(levels) AND cardinality(skill_ids) <= 150
            AND coalesce(array_ndims(skill_ids), 1) = 1 AND coalesce(array_ndims(levels), 1) = 1
            AND array_position(skill_ids, NULL) IS NULL AND array_position(levels, NULL) IS NULL
            AND 0 < ALL(skill_ids) AND 0 <= ALL(levels) AND 5 >= ALL(levels)
        );
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS game.skill_plan_milestones (
    milestone_id bytea PRIMARY KEY CHECK (octet_length(milestone_id) = 16 AND milestone_id <> decode(repeat('00', 16), 'hex')),
    plan_id bytea NOT NULL REFERENCES game.skill_plans(plan_id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('type', 'skill')),
    type_id integer NOT NULL CHECK (type_id > 0),
    level integer,
    description text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((kind = 'type' AND level IS NULL) OR (kind = 'skill' AND level IS NOT NULL AND level BETWEEN 1 AND 5))
);
CREATE INDEX IF NOT EXISTS skill_plan_milestones_plan_idx ON game.skill_plan_milestones(plan_id);
CREATE UNIQUE INDEX IF NOT EXISTS skill_plan_milestones_target_idx ON game.skill_plan_milestones(plan_id, kind, type_id, coalesce(level, 0));
CREATE TABLE IF NOT EXISTS game.skill_plan_milestone_progress (
    character_id bigint NOT NULL REFERENCES game.characters(character_id) ON DELETE CASCADE,
    milestone_id bytea NOT NULL REFERENCES game.skill_plan_milestones(milestone_id) ON DELETE CASCADE,
    required_sp bigint NOT NULL CHECK (required_sp >= 0),
    trained_sp bigint NOT NULL CHECK (trained_sp >= 0),
    queued_sp bigint NOT NULL CHECK (queued_sp >= 0),
    completed boolean NOT NULL,
    evaluated_at bigint NOT NULL,
    PRIMARY KEY (character_id, milestone_id)
);
ALTER TABLE game.skill_plan_milestone_progress ADD COLUMN IF NOT EXISTS valid boolean NOT NULL DEFAULT true;
CREATE INDEX IF NOT EXISTS skill_plan_milestone_progress_milestone_idx ON game.skill_plan_milestone_progress (milestone_id);
CREATE TABLE IF NOT EXISTS game.skill_plan_tracking (
    character_id bigint PRIMARY KEY REFERENCES game.characters(character_id) ON DELETE CASCADE,
    personal_plan_id bytea REFERENCES game.skill_plans(plan_id) ON DELETE CASCADE,
    certified_plan_id bigint CHECK (certified_plan_id BETWEEN 1 AND 4294967295),
    CHECK ((personal_plan_id IS NULL) <> (certified_plan_id IS NULL))
);
CREATE INDEX IF NOT EXISTS skill_plan_tracking_personal_plan_idx ON game.skill_plan_tracking (personal_plan_id) WHERE personal_plan_id IS NOT NULL;
DO $$
DECLARE bad record;
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema = 'game' AND table_name = 'skill_plans' AND column_name = 'active') THEN
        SELECT character_id, count(*) AS n INTO bad FROM game.skill_plans WHERE active GROUP BY character_id HAVING count(*) > 1 LIMIT 1;
        IF FOUND THEN RAISE EXCEPTION 'multiple active skill plans for character %', bad.character_id; END IF;
        SELECT p.character_id, p.plan_id INTO bad FROM game.skill_plans p
        JOIN game.skill_plan_tracking t ON t.character_id = p.character_id
        WHERE p.active AND (t.personal_plan_id IS DISTINCT FROM p.plan_id OR t.certified_plan_id IS NOT NULL) LIMIT 1;
        IF FOUND THEN RAISE EXCEPTION 'conflicting active skill plan for character %, plan %', bad.character_id, encode(bad.plan_id, 'hex'); END IF;
        INSERT INTO game.skill_plan_tracking(character_id, personal_plan_id)
            SELECT character_id, plan_id FROM game.skill_plans WHERE active ON CONFLICT (character_id) DO NOTHING;
        ALTER TABLE game.skill_plans DROP COLUMN active;
    END IF;
END $$;

-- Retail Serenity average market prices (crate::retail), loaded at startup.
CREATE TABLE IF NOT EXISTS game.retail_prices (
    type_id  integer PRIMARY KEY,
    average  double precision NOT NULL,
    adjusted double precision NOT NULL
);

-- New Eden Store: the account's PLEX vault (whole PLEX).
ALTER TABLE game.accounts ADD COLUMN IF NOT EXISTS plex_balance bigint NOT NULL DEFAULT 1000;

-- services/slash.rs / dao/accounts: exact 36-digit PLEX storage.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'game' AND table_name = 'accounts' AND column_name = 'plex_balance'
                 AND (data_type <> 'numeric' OR numeric_precision IS DISTINCT FROM 36 OR numeric_scale IS DISTINCT FROM 0)) THEN
        ALTER TABLE game.accounts ALTER COLUMN plex_balance TYPE numeric(36, 0);
    END IF;
END $$;

-- dao/accounts/plex: exact append-only account vault history and conversion references.
CREATE SEQUENCE IF NOT EXISTS game.plex_vault_reference_seq;
CREATE TABLE IF NOT EXISTS game.plex_vault_transactions (
    transaction_id bigserial PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES game.accounts,
    actor_char_id bigint,
    delta numeric(36,0) NOT NULL,
    balance_after numeric(36,0) NOT NULL,
    kind text NOT NULL,
    created bigint NOT NULL,
    item_id bigint,
    reference bigint
);
CREATE UNIQUE INDEX IF NOT EXISTS plex_vault_opening_user_idx ON game.plex_vault_transactions (user_id) WHERE kind = 'opening';
CREATE UNIQUE INDEX IF NOT EXISTS plex_vault_reference_idx ON game.plex_vault_transactions (reference) WHERE reference IS NOT NULL;
-- Market settlement identities owned by services/plex_vault.
ALTER TABLE game.plex_vault_transactions ADD COLUMN IF NOT EXISTS order_id bigint;
ALTER TABLE game.plex_vault_transactions ADD COLUMN IF NOT EXISTS trade_id bigint;
CREATE UNIQUE INDEX IF NOT EXISTS plex_vault_market_fill_idx ON game.plex_vault_transactions (order_id, trade_id, user_id) WHERE kind = 'market_fill';
CREATE UNIQUE INDEX IF NOT EXISTS plex_vault_market_refund_idx ON game.plex_vault_transactions (order_id) WHERE kind = 'market_refund';
-- Client vault history reads owned by dao/accounts/plex; covers the shared
-- user/nonopening filter and created/id descending order.
CREATE INDEX IF NOT EXISTS plex_vault_logged_user_created_idx ON game.plex_vault_transactions (user_id, created DESC, transaction_id DESC) WHERE kind <> 'opening';

-- Redeeming queue: items owed to an account (store purchases, login rewards),
-- turned into items when claimed onto a character.
CREATE TABLE IF NOT EXISTS game.redeem_tokens (
    token_id    bigserial PRIMARY KEY,
    user_id     bigint NOT NULL REFERENCES game.accounts,
    type_id     integer NOT NULL,
    quantity    bigint NOT NULL,
    label       text NOT NULL DEFAULT '',
    description text NOT NULL DEFAULT '',
    created     bigint NOT NULL  -- FILETIME
);
CREATE INDEX IF NOT EXISTS redeem_tokens_user_idx ON game.redeem_tokens (user_id);

-- Store purchases, for single-purchase and once-per-period offers.
CREATE TABLE IF NOT EXISTS game.store_purchases (
    user_id      bigint NOT NULL REFERENCES game.accounts,
    offer_id     integer NOT NULL,
    quantity     bigint NOT NULL,
    price        bigint NOT NULL,
    purchased_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS store_purchases_user_idx ON game.store_purchases (user_id, offer_id);

-- Seasonal login reward claims: one row per account per reward day.
CREATE TABLE IF NOT EXISTS game.login_reward_claims (
    user_id     bigint NOT NULL REFERENCES game.accounts,
    campaign_id integer NOT NULL,
    day         date NOT NULL,      -- reward date (after the daily turnover)
    clone_grade integer NOT NULL,
    PRIMARY KEY (user_id, campaign_id, day)
);

-- Seasonal Omega retrogrants: one audited grant per historical claim.
CREATE TABLE IF NOT EXISTS game.login_reward_retro_grants (
    user_id     bigint NOT NULL,
    campaign_id integer NOT NULL,
    day         date NOT NULL,
    type_id     integer NOT NULL,
    quantity    integer NOT NULL CHECK (quantity > 0),
    granted_at  bigint NOT NULL, -- FILETIME
    PRIMARY KEY (user_id, campaign_id, day),
    FOREIGN KEY (user_id, campaign_id, day)
        REFERENCES game.login_reward_claims (user_id, campaign_id, day)
);

-- dao/space_agents: committed server-placed anchors shared by a native agent scene.
-- NULLS NOT DISTINCT keeps missing dungeon/spawn metadata in one shared scene.
CREATE TABLE IF NOT EXISTS game.space_agent_scenes (
    solar_system_id bigint NOT NULL,
    dungeon_id      bigint,
    spawn_point_id  bigint,
    x              double precision NOT NULL CHECK (x > '-Infinity'::float8 AND x < 'Infinity'::float8),
    y              double precision NOT NULL CHECK (y > '-Infinity'::float8 AND y < 'Infinity'::float8),
    z              double precision NOT NULL CHECK (z > '-Infinity'::float8 AND z < 'Infinity'::float8),
    UNIQUE NULLS NOT DISTINCT (solar_system_id, dungeon_id, spawn_point_id)
);

-- Scene entities share the item allocator, but are never inventory/tradable item rows.
CREATE TABLE IF NOT EXISTS game.space_agent_locations (
    agent_id        bigint PRIMARY KEY,
    item_id         bigint NOT NULL UNIQUE DEFAULT nextval('game.items_item_id_seq'),
    solar_system_id bigint NOT NULL,
    x               double precision NOT NULL CHECK (x > '-Infinity'::float8 AND x < 'Infinity'::float8),
    y               double precision NOT NULL CHECK (y > '-Infinity'::float8 AND y < 'Infinity'::float8),
    z               double precision NOT NULL CHECK (z > '-Infinity'::float8 AND z < 'Infinity'::float8)
);
CREATE INDEX IF NOT EXISTS space_agent_locations_system_idx ON game.space_agent_locations (solar_system_id);

-- Agent missions: one per character and agent (services/missions.rs). The site is a
-- deadspace point in system_id; its NPCs are spawned on first approach.
CREATE TABLE IF NOT EXISTS game.agent_missions (
    character_id bigint NOT NULL REFERENCES game.characters,
    agent_id     bigint NOT NULL,
    mission_id   integer NOT NULL,   -- sde_native.missions key (contentID)
    dungeon_id   integer NOT NULL,
    faction_id   bigint NOT NULL,
    state        integer NOT NULL,   -- appConst.agentMissionState*
    system_id    bigint NOT NULL,
    x            double precision NOT NULL,
    y            double precision NOT NULL,
    z            double precision NOT NULL,
    reward_isk   bigint NOT NULL,
    reward_lp    bigint NOT NULL,
    offered_at   bigint NOT NULL,    -- FILETIME
    accepted_at  bigint,
    PRIMARY KEY (character_id, agent_id)
);

-- dao/missions/research: lazy research points; timestamps are FILETIME.
CREATE TABLE IF NOT EXISTS game.research_agents (
    character_id bigint NOT NULL REFERENCES game.characters,
    agent_id bigint NOT NULL,
    skill_type_id integer NOT NULL,
    started_at bigint NOT NULL,
    updated_at bigint NOT NULL,
    accrued_points double precision NOT NULL DEFAULT 0
        CHECK (accrued_points >= 0 AND accrued_points < 'Infinity'::float8),
    points_per_day double precision NOT NULL
        CHECK (points_per_day > 0 AND points_per_day < 'Infinity'::float8),
    PRIMARY KEY (character_id, agent_id)
);

-- Fitted modules' online state (dogma effectOnline), kept across sessions.
ALTER TABLE game.items ADD COLUMN IF NOT EXISTS online boolean NOT NULL DEFAULT false;

-- Saved ship fittings (charFittingMgr): fit_* arrays are fitData (typeID, flag, qty) rows.
CREATE TABLE IF NOT EXISTS game.fittings (
    fitting_id   bigserial PRIMARY KEY,
    owner_id     bigint NOT NULL,
    name         text NOT NULL DEFAULT '',
    description  text NOT NULL DEFAULT '',
    ship_type_id integer NOT NULL,
    fit_types    integer[] NOT NULL DEFAULT '{}',
    fit_flags    integer[] NOT NULL DEFAULT '{}',
    fit_qty      bigint[] NOT NULL DEFAULT '{}'
);
-- dao/fittings: preserve legacy array bounds and elements when widening quantities.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'game' AND table_name = 'fittings' AND column_name = 'fit_qty'
                 AND data_type = 'ARRAY' AND udt_schema = 'pg_catalog' AND udt_name = '_int4') THEN
        ALTER TABLE game.fittings ALTER COLUMN fit_qty TYPE bigint[] USING fit_qty::bigint[];
    ELSIF NOT EXISTS (SELECT 1 FROM information_schema.columns
                      WHERE table_schema = 'game' AND table_name = 'fittings' AND column_name = 'fit_qty'
                        AND data_type = 'ARRAY' AND udt_schema = 'pg_catalog' AND udt_name = '_int8') THEN
        RAISE EXCEPTION 'unsupported game.fittings.fit_qty type';
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS fittings_owner_idx ON game.fittings (owner_id);

-- Charges loaded in fitted modules. The client keys them as the sublocation
-- (shipID, flagID, typeID), not as inventory items (services/combat.rs).
CREATE TABLE IF NOT EXISTS game.module_charges (
    ship_id  bigint NOT NULL,
    flag_id  integer NOT NULL,
    type_id  integer NOT NULL,
    quantity bigint NOT NULL,
    PRIMARY KEY (ship_id, flag_id)
);
-- dao/items/charges: loaded magazines retain exact instance-binding identity.
ALTER TABLE game.module_charges ADD COLUMN IF NOT EXISTS binding_owner bigint REFERENCES game.characters(character_id);

-- In-flight reload reservations (dao/items/pending_reloads).
CREATE TABLE IF NOT EXISTS game.pending_reloads (
    reload_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner_id  bigint NOT NULL,
    ship_id   bigint NOT NULL,
    module_id bigint NOT NULL,
    flag_id   integer NOT NULL,
    type_id   integer NOT NULL,
    quantity  bigint NOT NULL CHECK (quantity > 0)
);

CREATE INDEX IF NOT EXISTS pending_reloads_ship_id_idx ON game.pending_reloads (ship_id);
-- inventorycommon.const.flagCargo = 5; legacy reloads previously returned to cargo.
ALTER TABLE game.pending_reloads ADD COLUMN IF NOT EXISTS source_flag integer NOT NULL DEFAULT 5;
ALTER TABLE game.pending_reloads ADD COLUMN IF NOT EXISTS source_location_id bigint;
UPDATE game.pending_reloads SET source_location_id = ship_id WHERE source_location_id IS NULL;
ALTER TABLE game.pending_reloads ALTER COLUMN source_location_id SET NOT NULL;
CREATE INDEX IF NOT EXISTS pending_reloads_source_idx ON game.pending_reloads (source_location_id, source_flag);
ALTER TABLE game.pending_reloads ADD COLUMN IF NOT EXISTS binding_owner bigint REFERENCES game.characters(character_id);

-- Weapon groups: each slave module fires with its master.
CREATE TABLE IF NOT EXISTS game.weapon_banks (
    ship_id   bigint NOT NULL,
    master_id bigint NOT NULL,
    slave_id  bigint PRIMARY KEY
);
CREATE INDEX IF NOT EXISTS weapon_banks_ship_master_idx ON game.weapon_banks (ship_id, master_id);

-- Militias a player corporation's members may enlist in directly (fwCharacterEnlistmentMgr).
CREATE TABLE IF NOT EXISTS game.corp_enlistment_factions (
    corporation_id bigint NOT NULL,
    faction_id     bigint NOT NULL,
    PRIMARY KEY (corporation_id, faction_id)
);

-- Exploration (services/exploration.rs): cosmic anomalies and signatures per solar system,
-- wormhole connections (both ends share lifetime and mass), hackable site containers.
CREATE SEQUENCE IF NOT EXISTS game.exploration_site_seq START 9500000000000;
CREATE TABLE IF NOT EXISTS game.exploration_systems (
    system_id    bigint PRIMARY KEY,
    generated_at bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS game.exploration_sites (
    site_id         bigint PRIMARY KEY,
    system_id       bigint NOT NULL,
    target          text NOT NULL,
    kind            smallint NOT NULL,          -- 0 anomaly, 1 signature
    strength_attr   bigint NOT NULL,
    ease            double precision NOT NULL,
    dungeon_id      bigint,
    name_id         bigint,
    archetype       bigint,
    faction         bigint,
    difficulty      bigint NOT NULL,
    x               double precision NOT NULL,
    y               double precision NOT NULL,
    z               double precision NOT NULL,
    overlay_x       double precision NOT NULL,
    overlay_y       double precision NOT NULL,
    overlay_z       double precision NOT NULL,
    deviation       double precision NOT NULL,
    in_space        boolean NOT NULL DEFAULT false,
    containers      bigint[],                   -- hackable containers (game.items) once spawned
    hacked          bigint[] NOT NULL DEFAULT '{}',
    wh_type         integer,
    wh_dest_system  bigint,
    wh_dest_class   bigint,
    wh_other        bigint,
    wh_born         bigint,
    wh_life_minutes double precision,
    wh_mass_max     double precision,
    wh_mass_used    double precision,
    wh_jump_mass    double precision,
    wh_nebula       bigint
);
CREATE INDEX IF NOT EXISTS exploration_sites_system ON game.exploration_sites (system_id);
-- Exploration definitions bind once; coordinates and player facts remain unchanged.
ALTER TABLE game.exploration_sites ADD COLUMN IF NOT EXISTS content_version text;
-- Durable hacking failure counts and claimed response generations belong to the site.
ALTER TABLE game.exploration_sites ADD COLUMN IF NOT EXISTS failed_hacks jsonb NOT NULL DEFAULT '{}';
-- Signatures a character has scanned down to a warpable result.
CREATE TABLE IF NOT EXISTS game.exploration_scanned (
    character_id bigint NOT NULL,
    site_id      bigint NOT NULL,
    PRIMARY KEY (character_id, site_id)
);

-- Mission content beyond kill missions (services/missions.rs): talk-to-agent, courier,
-- trade and agent-interaction steps, and the epic arc a mission belongs to.
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS kind text NOT NULL DEFAULT 'kill';
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS arc_id bigint;
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS dest_agent bigint;
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS cargo_type integer;
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS cargo_qty integer;
-- Mission bonus quotes freeze the SDE's whole-ISK reward and interval in minutes.
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS bonus_isk bigint NOT NULL DEFAULT 0;
ALTER TABLE game.agent_missions ADD COLUMN IF NOT EXISTS bonus_minutes bigint NOT NULL DEFAULT 0;
-- Epic arc progress per character: steps unlocked, accepted, completed or quit.
CREATE TABLE IF NOT EXISTS game.epic_arc_missions (
    character_id bigint NOT NULL,
    arc_id       bigint NOT NULL,
    mission_id   integer NOT NULL,
    state        text NOT NULL,      -- unlocked | accepted | completed | quit
    accepted_at  bigint,
    completed_at bigint,
    quit_at      bigint,
    PRIMARY KEY (character_id, arc_id, mission_id)
);

-- Character deletion (charUnboundMgr.PrepareCharacterForDelete): when the biomass queue
-- lets the character go (FILETIME); DeleteCharacter then marks it deleted.
ALTER TABLE game.characters ADD COLUMN IF NOT EXISTS delete_prepare_at bigint;

-- The AIR new player experience state per character (services/npe.rs):
-- storylines.common.airnpeconstants.AirNpeState (1 active, 2 completed, 3 skipped).
CREATE TABLE IF NOT EXISTS game.air_npe_state (
    character_id bigint PRIMARY KEY,
    state        smallint NOT NULL,
    changed_at   bigint NOT NULL
);

-- Legacy integer-ID tasks (services/legacy_achievements), independent of UUID achievements.
CREATE TABLE IF NOT EXISTS game.legacy_achievement_states (
    character_id bigint PRIMARY KEY REFERENCES game.characters(character_id) ON DELETE CASCADE,
    has_ever_warped boolean NOT NULL DEFAULT false,
    completed_dict jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE TABLE IF NOT EXISTS game.legacy_achievement_statistics (
    character_id bigint NOT NULL REFERENCES game.characters(character_id) ON DELETE CASCADE,
    event_name text NOT NULL,
    value bigint NOT NULL CHECK (value >= 0),
    PRIMARY KEY (character_id, event_name)
);

-- Mining (services/mining.rs): rocks of asteroid belts and of ore/ice/gas sites
-- (field_id: the belt's celestial ID or the exploration site ID), and belts' regrowth.
CREATE SEQUENCE IF NOT EXISTS game.asteroid_seq START 9700000000000;
CREATE TABLE IF NOT EXISTS game.asteroids (
    asteroid_id       bigint PRIMARY KEY DEFAULT nextval('game.asteroid_seq'),
    system_id         bigint NOT NULL,
    field_id          bigint NOT NULL,
    type_id           integer NOT NULL,
    quantity          bigint NOT NULL,
    original_quantity bigint NOT NULL,
    radius            real,
    x                 double precision NOT NULL,
    y                 double precision NOT NULL,
    z                 double precision NOT NULL
);
CREATE INDEX IF NOT EXISTS asteroids_system ON game.asteroids (system_id);
CREATE TABLE IF NOT EXISTS game.asteroid_fields (
    field_id    bigint PRIMARY KEY,
    system_id   bigint NOT NULL,
    grown_at    bigint NOT NULL,
    depleted_at bigint
);

-- Personal mining deliveries (dao/mining_ledger.rs); event_time is FILETIME.
CREATE TABLE IF NOT EXISTS game.character_mining_ledger (
    log_id bigserial PRIMARY KEY,
    character_id bigint NOT NULL,
    event_time bigint NOT NULL,
    solar_system_id bigint NOT NULL,
    type_id integer NOT NULL,
    quantity bigint NOT NULL CHECK (quantity > 0),
    quantity_wasted bigint NOT NULL CHECK (quantity_wasted >= 0)
);
CREATE INDEX IF NOT EXISTS character_mining_ledger_character_time
    ON game.character_mining_ledger (character_id, event_time DESC, log_id DESC);
CREATE INDEX IF NOT EXISTS character_mining_ledger_time
    ON game.character_mining_ledger (event_time);

-- Durable mining progress snapshots; legacy rows were already consumed.
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS progress_aggregated boolean NOT NULL DEFAULT true;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS source_ship_id bigint;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS source_ship_type_id integer;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS corporation_id bigint;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS alliance_id bigint;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS faction_id bigint;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS resource_kind text;
ALTER TABLE game.character_mining_ledger ADD COLUMN IF NOT EXISTS unit_volume_m3 double precision;
CREATE INDEX IF NOT EXISTS character_mining_ledger_pending
    ON game.character_mining_ledger (log_id) WHERE NOT progress_aggregated;

-- Durable scheduler (dao/jobs.rs); all timestamps are FILETIME ticks.
CREATE SEQUENCE IF NOT EXISTS game.jobs_lease_seq;
CREATE TABLE IF NOT EXISTS game.jobs (
    job_id text PRIMARY KEY,
    kind text NOT NULL,
    due_at bigint NOT NULL,
    payload text NOT NULL DEFAULT '{}',
    state text NOT NULL CHECK (state IN ('scheduled', 'running', 'dead')),
    attempt integer NOT NULL DEFAULT 0,
    lease_until bigint,
    lease_token bigint,
    last_error text,
    created_at bigint NOT NULL,
    updated_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS jobs_due ON game.jobs (state, due_at);
-- Upgrade site deadlines are fetched and cancelled by their exact source Hub.
CREATE INDEX IF NOT EXISTS jobs_sov_upgrade_sites_source_idx
    ON game.jobs (((payload::jsonb->>'hub')::bigint))
    WHERE kind='sov-upgrade.sites';
-- Lua script-owned typed persistent values.
CREATE TABLE IF NOT EXISTS game.lua_store (
    script text NOT NULL,
    key text NOT NULL,
    value jsonb NOT NULL,
    PRIMARY KEY (script, key)
);
-- Immutable server-authored policy packages (dao/lua_content).
CREATE TABLE IF NOT EXISTS game.lua_content_versions (
    namespace text NOT NULL CHECK (namespace <> ''),
    version text NOT NULL CHECK (version <> ''),
    schema_version integer NOT NULL CHECK (schema_version > 0),
    compiler_identity text NOT NULL CHECK (compiler_identity <> ''),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    PRIMARY KEY (namespace, version)
);
-- Payload removal is an explicit authenticated deployment cutover, never startup DDL.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema = 'game'
               AND table_name = 'lua_content_versions' AND column_name IN ('registration', 'source', 'data')) THEN
        IF EXISTS (SELECT 1 FROM game.lua_content_versions) THEN
            RAISE EXCEPTION 'Legacy Lua content payloads require export: stop old server, back up database, run python3 scripts/lua-content-pack.py --pack-dir <content-pack> --cutover (see docs/setup.md)';
        END IF;
        ALTER TABLE game.lua_content_versions DROP COLUMN IF EXISTS registration,
            DROP COLUMN IF EXISTS source, DROP COLUMN IF EXISTS data;
    END IF;
END $$;

-- Durable publication order for all retained Lua packages (dao/lua_content/activations).
CREATE TABLE IF NOT EXISTS game.lua_content_activations (
    ordinal bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    namespace text NOT NULL,
    version text NOT NULL,
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    published_at bigint NOT NULL CHECK (published_at > 0),
    FOREIGN KEY (namespace, version) REFERENCES game.lua_content_versions(namespace, version) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS lua_content_activations_namespace_ordinal_idx
    ON game.lua_content_activations (namespace, ordinal DESC);

-- Persistent adaptation chip ledger (dao/ship_adaption).
CREATE TABLE IF NOT EXISTS game.ship_adaption_characters (
    character_id bigint PRIMARY KEY REFERENCES game.characters(character_id),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    content_namespace text NOT NULL CHECK (content_namespace = 'ship_adaption'),
    content_version text NOT NULL,
    FOREIGN KEY (content_namespace, content_version)
        REFERENCES game.lua_content_versions(namespace, version) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS game.ship_adaption_chips (
    character_id bigint NOT NULL REFERENCES game.ship_adaption_characters(character_id),
    type_id integer NOT NULL,
    balance bigint NOT NULL CHECK (balance >= 0 AND balance <= 4294967295),
    PRIMARY KEY (character_id, type_id)
);

-- Sovereignty Hub persistence (dao/sovereignty); callers lock policy before systems.
CREATE TABLE IF NOT EXISTS game.sov_systems (
    system_id bigint PRIMARY KEY,
    hub_item_id bigint UNIQUE,
    claim_corporation_id bigint,
    alliance_id bigint,
    claim_time bigint,
    ownership_epoch bigint NOT NULL DEFAULT 0,
    revision bigint NOT NULL DEFAULT 0,
    CONSTRAINT sov_systems_claim_group CHECK (
        (claim_corporation_id IS NULL AND alliance_id IS NULL AND claim_time IS NULL) OR
        (hub_item_id IS NOT NULL AND claim_corporation_id IS NOT NULL AND alliance_id IS NOT NULL AND claim_time IS NOT NULL)),
    CONSTRAINT sov_systems_epoch_revision CHECK (ownership_epoch >= 0 AND revision >= 0)
);
CREATE INDEX IF NOT EXISTS sov_systems_claim_corporation_idx
    ON game.sov_systems (claim_corporation_id, system_id) WHERE claim_corporation_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS game.sov_structures (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE RESTRICT,
    system_id bigint NOT NULL UNIQUE REFERENCES game.sov_systems(system_id) ON DELETE RESTRICT,
    source_item_id bigint NOT NULL,
    deployer_character_id bigint NOT NULL,
    deployer_corporation_id bigint NOT NULL,
    deployed_at bigint NOT NULL,
    content_namespace text NOT NULL,
    content_version text NOT NULL,
    self_destruct_due_at bigint,
    self_destruct_actor bigint,
    CONSTRAINT sov_structures_destruct_pair CHECK ((self_destruct_due_at IS NULL) = (self_destruct_actor IS NULL)),
    UNIQUE (item_id, system_id),
    FOREIGN KEY (content_namespace, content_version) REFERENCES game.lua_content_versions(namespace, version) ON DELETE RESTRICT
);
-- Workforce is a capacity projection, never a population wallet.
CREATE TABLE IF NOT EXISTS game.sov_workforce (
    hub bigint PRIMARY KEY REFERENCES game.sov_structures(item_id) ON DELETE CASCADE,
    epoch bigint NOT NULL CHECK (epoch >= 0),
    mode text NOT NULL CHECK (mode IN ('inactive','transit','import','export')),
    sources bigint[] NOT NULL DEFAULT '{}',
    destination bigint,
    amount bigint NOT NULL DEFAULT 0 CHECK (amount >= 0),
    state text NOT NULL,
    route bigint[] NOT NULL DEFAULT '{}',
    CHECK ((mode = 'import' OR cardinality(sources) = 0)
       AND (mode = 'export' OR (destination IS NULL AND amount = 0))),
    CHECK (destination IS NULL OR destination > 0)
);

-- Installed upgrades are real custodied items; fuel has one exact balance/debt.
CREATE TABLE IF NOT EXISTS game.sov_hub_infrastructure (
    hub_id bigint PRIMARY KEY REFERENCES game.sov_structures(item_id) ON DELETE CASCADE,
    epoch bigint NOT NULL CHECK (epoch >= 0),
    fuel_acl bigint REFERENCES game.access_groups(group_id) ON DELETE SET NULL,
    settled_at bigint NOT NULL,
    effects_revision bigint NOT NULL DEFAULT 0 CHECK (effects_revision >= 0),
    definition_version text NOT NULL,
    definition_namespace text NOT NULL DEFAULT 'sov_upgrades' CHECK (definition_namespace = 'sov_upgrades'),
    frozen boolean NOT NULL DEFAULT false,
    power bigint NOT NULL DEFAULT 0 CHECK (power >= 0),
    workforce bigint NOT NULL DEFAULT 0 CHECK (workforce >= 0),
    power_allocated bigint NOT NULL DEFAULT 0 CHECK (power_allocated >= 0),
    workforce_allocated bigint NOT NULL DEFAULT 0 CHECK (workforce_allocated >= 0),
    FOREIGN KEY (definition_namespace,definition_version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS game.sov_hub_fuels (
    hub_id bigint NOT NULL REFERENCES game.sov_hub_infrastructure(hub_id) ON DELETE CASCADE,
    fuel_type_id integer NOT NULL,
    amount bigint NOT NULL CHECK (amount >= 0),
    debt bigint NOT NULL DEFAULT 0 CHECK (debt >= 0 AND debt < 36000000000),
    burned_per_hour bigint NOT NULL DEFAULT 0 CHECK (burned_per_hour >= 0),
    PRIMARY KEY (hub_id, fuel_type_id),
    CHECK (amount > 0 OR debt = 0)
);
CREATE TABLE IF NOT EXISTS game.sov_hub_upgrades (
    hub_id bigint NOT NULL REFERENCES game.sov_hub_infrastructure(hub_id) ON DELETE CASCADE,
    upgrade_type_id integer NOT NULL,
    installation_item_id bigint NOT NULL UNIQUE REFERENCES game.items(item_id) ON DELETE RESTRICT,
    priority bigint NOT NULL CHECK (priority >= 0),
    configured_online boolean NOT NULL,
    power_state integer NOT NULL CHECK (power_state BETWEEN 1 AND 4),
    startup_paid boolean NOT NULL DEFAULT false,
    PRIMARY KEY (hub_id, upgrade_type_id),
    UNIQUE (hub_id, priority) DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE IF NOT EXISTS game.sov_upgrade_site_clocks (
    hub_id bigint NOT NULL REFERENCES game.sov_hub_infrastructure(hub_id) ON DELETE CASCADE,
    upgrade_type_id integer NOT NULL,
    effect_index bigint NOT NULL CHECK (effect_index >= 0),
    slot bigint NOT NULL CHECK (slot >= 0),
    ownership_epoch bigint NOT NULL,
    eligible boolean NOT NULL,
    next_spawn_at bigint NOT NULL,
    spawned_at bigint,
    ordinal bigint NOT NULL DEFAULT 0 CHECK (ordinal >= 0),
    site_id bigint UNIQUE,
    PRIMARY KEY (hub_id, upgrade_type_id, effect_index, slot)
);
CREATE TABLE IF NOT EXISTS game.sov_capture_targets (
    target_item_id bigint PRIMARY KEY REFERENCES game.sov_structures(item_id) ON DELETE RESTRICT,
    system_id bigint NOT NULL REFERENCES game.sov_systems(system_id) ON DELETE RESTRICT,
    ownership_epoch bigint NOT NULL,
    controlling_team bigint,
    scoring_team bigint,
    defender_team bigint NOT NULL,
    score double precision NOT NULL,
    rate double precision NOT NULL,
    blocked boolean NOT NULL,
    score_sim_time bigint NOT NULL,
    checkpoint_wall_time bigint NOT NULL,
    revision bigint NOT NULL,
    capture_time_seconds double precision NOT NULL,
    defensive_regen_rate double precision NOT NULL,
    checkpoint_interval_ms bigint NOT NULL,
    content_namespace text NOT NULL,
    content_version text NOT NULL,
    CONSTRAINT sov_capture_revision CHECK (ownership_epoch >= 0 AND revision >= 0),
    CONSTRAINT sov_capture_score CHECK (score >= 0 AND score <= 1),
    CONSTRAINT sov_capture_rate CHECK (rate > '-Infinity'::float8 AND rate < 'Infinity'::float8 AND (NOT blocked OR rate = 0)),
    CONSTRAINT sov_capture_parameters CHECK (capture_time_seconds > 0 AND capture_time_seconds < 'Infinity'::float8 AND defensive_regen_rate >= 0 AND defensive_regen_rate < 'Infinity'::float8 AND checkpoint_interval_ms > 0),
    FOREIGN KEY (target_item_id, system_id) REFERENCES game.sov_structures(item_id, system_id) ON DELETE RESTRICT,
    FOREIGN KEY (content_namespace, content_version) REFERENCES game.lua_content_versions(namespace, version) ON DELETE RESTRICT
);
-- Command nodes are real items, not synthetic sovereignty structures.
ALTER TABLE game.sov_capture_targets DROP CONSTRAINT IF EXISTS sov_capture_targets_target_item_id_fkey;
ALTER TABLE game.sov_capture_targets DROP CONSTRAINT IF EXISTS sov_capture_targets_target_item_id_system_id_fkey;
ALTER TABLE game.sov_capture_targets DROP CONSTRAINT IF EXISTS sov_capture_targets_system_id_fkey;
CREATE TABLE IF NOT EXISTS game.sov_campaigns (
    campaign_id bigint GENERATED ALWAYS AS IDENTITY (START WITH 10250000000000 MINVALUE 10250000000000 MAXVALUE 10299999999999 NO CYCLE) PRIMARY KEY,
    source_item_id bigint NOT NULL, source_system_id bigint NOT NULL,
    constellation_id bigint NOT NULL, corporation_id bigint NOT NULL, defender_id bigint NOT NULL,
    ownership_epoch bigint NOT NULL, source_revision bigint NOT NULL,
    event_type bigint NOT NULL, starts_at bigint NOT NULL, adm double precision NOT NULL CHECK (adm >= 1 AND adm <= 6),
    defender_score bigint NOT NULL CHECK (defender_score BETWEEN 0 AND 100),
    state bigint NOT NULL CHECK (state BETWEEN 0 AND 4), revision bigint NOT NULL,
    seed bigint NOT NULL, next_spawn_at bigint NOT NULL, next_ordinal bigint NOT NULL,
    target_nodes bigint NOT NULL, resolved_at bigint,
    content_namespace text NOT NULL, content_version text NOT NULL,
    FOREIGN KEY (content_namespace,content_version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT
);
CREATE UNIQUE INDEX IF NOT EXISTS sov_campaign_active_source ON game.sov_campaigns(source_item_id,ownership_epoch) WHERE state IN (0,1);
CREATE UNIQUE INDEX IF NOT EXISTS sov_campaign_active_hub ON game.sov_campaigns(source_item_id) WHERE state IN (0,1);
CREATE TABLE IF NOT EXISTS game.sov_command_nodes (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE RESTRICT,
    campaign_id bigint NOT NULL REFERENCES game.sov_campaigns(campaign_id) ON DELETE RESTRICT,
    system_id bigint NOT NULL, spawn_ordinal bigint NOT NULL,
    UNIQUE(campaign_id,spawn_ordinal)
);
CREATE INDEX IF NOT EXISTS sov_nodes_system ON game.sov_command_nodes(system_id,item_id);
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname='sov_capture_item' AND conrelid='game.sov_capture_targets'::regclass) THEN
        ALTER TABLE game.sov_capture_targets ADD CONSTRAINT sov_capture_item FOREIGN KEY(target_item_id) REFERENCES game.items(item_id) ON DELETE RESTRICT;
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS game.sov_alliance_policy (
    alliance_id bigint PRIMARY KEY,
    current_capital_system bigint,
    last_capital_changed_at bigint,
    capital_lost_at bigint,
    capital_change_not_before bigint,
    revision bigint NOT NULL DEFAULT 0,
    CONSTRAINT sov_policy_revision CHECK (revision >= 0)
);
-- Alliance policy deadlines are frozen authored decisions, not deployment settings.
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS pending_capital_system bigint;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS pending_capital_epoch bigint;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS pending_effective_at bigint;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS pending_content_version text;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS current_prime_hour bigint;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS pending_prime_hour bigint;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS prime_valid_after bigint;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS prime_content_version text;
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname='sov_policy_pending' AND conrelid='game.sov_alliance_policy'::regclass) THEN
        ALTER TABLE game.sov_alliance_policy ADD CONSTRAINT sov_policy_pending CHECK (
            (pending_capital_system IS NULL AND pending_capital_epoch IS NULL AND pending_effective_at IS NULL AND pending_content_version IS NULL)
            OR (pending_capital_system IS NOT NULL AND pending_capital_epoch IS NOT NULL AND pending_effective_at IS NOT NULL AND pending_content_version IS NOT NULL
                AND pending_capital_epoch >= 0 AND pending_capital_system IS DISTINCT FROM current_capital_system
                AND (capital_change_not_before IS NULL OR pending_effective_at >= capital_change_not_before)));
        ALTER TABLE game.sov_alliance_policy ADD CONSTRAINT sov_policy_prime CHECK (
            (pending_prime_hour IS NULL AND prime_valid_after IS NULL AND prime_content_version IS NULL)
            OR (pending_prime_hour IS NOT NULL AND prime_valid_after IS NOT NULL AND prime_content_version IS NOT NULL));
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS sov_policy_capital_due ON game.sov_alliance_policy(pending_effective_at) WHERE pending_effective_at IS NOT NULL;
ALTER TABLE game.sov_alliance_policy ADD COLUMN IF NOT EXISTS content_namespace text NOT NULL DEFAULT 'sovereignty' CHECK (content_namespace='sovereignty');
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname='sov_policy_capital_content' AND conrelid='game.sov_alliance_policy'::regclass) THEN
        ALTER TABLE game.sov_alliance_policy ADD CONSTRAINT sov_policy_capital_content FOREIGN KEY (content_namespace,pending_content_version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT;
        ALTER TABLE game.sov_alliance_policy ADD CONSTRAINT sov_policy_prime_content FOREIGN KEY (content_namespace,prime_content_version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT;
    END IF;
END $$;
-- Frozen vulnerability promises retain both authored policy identities.
CREATE TABLE IF NOT EXISTS game.sov_windows (
    system_id bigint NOT NULL,
    ownership_epoch bigint NOT NULL,
    day bigint NOT NULL,
    frozen_at bigint NOT NULL,
    starts_at bigint NOT NULL,
    ends_at bigint NOT NULL,
    prime_hour bigint NOT NULL,
    capital boolean NOT NULL,
    adm double precision NOT NULL,
    content_namespace text NOT NULL DEFAULT 'sovereignty' CHECK (content_namespace='sovereignty'),
    content_version text NOT NULL,
    index_namespace text NOT NULL DEFAULT 'sovereignty_indices' CHECK (index_namespace='sovereignty_indices'),
    index_version text NOT NULL,
    state bigint NOT NULL DEFAULT 0 CHECK (state IN (0,1)),
    PRIMARY KEY (system_id,ownership_epoch,day),
    CHECK (starts_at < ends_at AND adm >= 1 AND adm < 'Infinity'::float8),
    FOREIGN KEY (content_namespace,content_version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT,
    FOREIGN KEY (index_namespace,index_version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT
);
CREATE UNIQUE INDEX IF NOT EXISTS sov_windows_engaged ON game.sov_windows(system_id,ownership_epoch) WHERE state=1;
ALTER TABLE game.sov_windows DROP CONSTRAINT IF EXISTS sov_windows_state_check;
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname='sov_windows_state' AND conrelid='game.sov_windows'::regclass) THEN
        ALTER TABLE game.sov_windows ADD CONSTRAINT sov_windows_state CHECK (state IN (0,1,2));
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS game.sov_history (
    history_id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    system_id bigint NOT NULL,
    hub_item_id bigint NOT NULL,
    old_corporation_id bigint,
    new_corporation_id bigint,
    old_alliance_id bigint,
    new_alliance_id bigint,
    old_epoch bigint NOT NULL,
    new_epoch bigint NOT NULL,
    reason text NOT NULL,
    at bigint NOT NULL,
    actor_id bigint,
    operation_key text NOT NULL UNIQUE,
    content_namespace text NOT NULL,
    content_version text NOT NULL,
    CONSTRAINT sov_history_epochs CHECK (old_epoch >= 0 AND new_epoch >= 0),
    FOREIGN KEY (content_namespace, content_version) REFERENCES game.lua_content_versions(namespace, version) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS sov_history_time_idx ON game.sov_history (at DESC, history_id DESC);
CREATE TABLE IF NOT EXISTS game.sov_link_sources (
    character_id bigint PRIMARY KEY REFERENCES game.characters(character_id) ON DELETE RESTRICT,
    revision bigint NOT NULL DEFAULT 0,
    CONSTRAINT sov_link_sources_revision CHECK (revision >= 0)
);
CREATE TABLE IF NOT EXISTS game.sov_link_source_changes (
    character_id bigint NOT NULL REFERENCES game.sov_link_sources(character_id) ON DELETE RESTRICT,
    revision bigint NOT NULL,
    effective_at bigint NOT NULL,
    PRIMARY KEY (character_id, revision),
    CONSTRAINT sov_link_source_changes_revision CHECK (revision > 0)
);

-- Sovereignty development-index points state and replay checkpoints
-- (dao/sovereignty/development). Rows are independent of Hub deployment and
-- claim ownership; nothing cascades from sov_systems or its deletion. A
-- checkpoint_at marks that every fact strictly before it is already folded
-- into the stored points, while facts at exactly checkpoint_at are not.
CREATE TABLE IF NOT EXISTS game.sov_development (
    system_id bigint PRIMARY KEY CHECK (system_id > 0),
    military_points double precision NOT NULL,
    industrial_points double precision NOT NULL,
    evaluated_at bigint NOT NULL,
    revision bigint NOT NULL DEFAULT 0,
    activation_ordinal bigint NOT NULL,
    trend_start_at bigint NOT NULL,
    military_trend_base double precision NOT NULL,
    industrial_trend_base double precision NOT NULL,
    tail_occurred_at bigint,
    tail_namespace text,
    tail_source_key text,
    tail_ordinal bigint,
    tail_slice_id bigint,
    CONSTRAINT sov_development_finite CHECK (
        military_points >= 0 AND military_points < 'Infinity'::float8 AND
        industrial_points >= 0 AND industrial_points < 'Infinity'::float8 AND
        military_trend_base >= 0 AND military_trend_base < 'Infinity'::float8 AND
        industrial_trend_base >= 0 AND industrial_trend_base < 'Infinity'::float8),
    CONSTRAINT sov_development_state CHECK (evaluated_at > 0 AND revision >= 0 AND trend_start_at > 0 AND trend_start_at <= evaluated_at),
    CONSTRAINT sov_development_tail_group CHECK (
        (tail_occurred_at IS NULL AND tail_namespace IS NULL AND tail_source_key IS NULL AND tail_ordinal IS NULL AND tail_slice_id IS NULL) OR
        (tail_occurred_at IS NOT NULL AND tail_namespace IS NOT NULL AND tail_source_key IS NOT NULL AND tail_ordinal IS NOT NULL AND tail_slice_id IS NOT NULL)),
    FOREIGN KEY (activation_ordinal) REFERENCES game.lua_content_activations(ordinal) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS game.sov_development_checkpoints (
    system_id bigint NOT NULL REFERENCES game.sov_development(system_id) ON DELETE RESTRICT,
    checkpoint_at bigint NOT NULL,
    military_points double precision NOT NULL,
    industrial_points double precision NOT NULL,
    activation_ordinal bigint NOT NULL,
    PRIMARY KEY (system_id, checkpoint_at),
    CONSTRAINT sov_development_checkpoint_finite CHECK (
        checkpoint_at > 0 AND
        military_points >= 0 AND military_points < 'Infinity'::float8 AND
        industrial_points >= 0 AND industrial_points < 'Infinity'::float8),
    FOREIGN KEY (activation_ordinal) REFERENCES game.lua_content_activations(ordinal) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS sov_systems_claim_time_idx
    ON game.sov_systems (system_id) WHERE claim_time IS NOT NULL;

-- Direct station trades (services/trade): container IDs share the item sequence.
CREATE TABLE IF NOT EXISTS game.trades (
    trade_id bigint PRIMARY KEY DEFAULT nextval('game.items_item_id_seq'),
    station_id bigint NOT NULL,
    char_a bigint NOT NULL,
    char_b bigint NOT NULL,
    money_a numeric NOT NULL DEFAULT 0,
    money_b numeric NOT NULL DEFAULT 0,
    accepted_a boolean NOT NULL DEFAULT false,
    accepted_b boolean NOT NULL DEFAULT false,
    state text NOT NULL CHECK (state IN ('open', 'done', 'cancelled')),
    created_at bigint NOT NULL,
    updated_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS trades_open_char_a_idx ON game.trades (char_a) WHERE state = 'open';
CREATE INDEX IF NOT EXISTS trades_open_char_b_idx ON game.trades (char_b) WHERE state = 'open';
CREATE INDEX IF NOT EXISTS trades_open_trade_idx ON game.trades (trade_id) WHERE state = 'open';
CREATE TABLE IF NOT EXISTS game.trade_items (
    item_id bigint PRIMARY KEY,
    trade_id bigint NOT NULL REFERENCES game.trades(trade_id),
    owner_id bigint NOT NULL,
    origin_location bigint NOT NULL,
    origin_flag integer NOT NULL
);
CREATE INDEX IF NOT EXISTS trade_items_trade_id ON game.trade_items (trade_id);
-- Align item IDs with existing trade container IDs.
SELECT setval('game.items_item_id_seq', GREATEST(
    (SELECT last_value FROM game.items_item_id_seq),
    (SELECT max(item_id) FROM game.items),
    (SELECT max(trade_id) FROM game.trades),
    1000000000000
), true);

-- Player bounties and kill rights (dao/bounties.rs, dao/kill_rights.rs).
CREATE TABLE IF NOT EXISTS game.bounties (
    target_id bigint PRIMARY KEY,
    kind smallint NOT NULL,
    amount numeric(36,2) NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS game.bounty_contributions (
    contribution_id bigserial PRIMARY KEY,
    target_id bigint NOT NULL,
    placer_id bigint NOT NULL,
    amount numeric(36,2) NOT NULL,
    placed_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS bounty_contributions_target_idx ON game.bounty_contributions (target_id);
CREATE TABLE IF NOT EXISTS game.bounty_payouts (
    killmail_id bigint PRIMARY KEY,
    hunter_id bigint NOT NULL,
    amount numeric(36,2) NOT NULL,
    paid_at bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS game.kill_rights (
    kill_right_id bigserial PRIMARY KEY,
    from_id bigint NOT NULL,
    to_id bigint NOT NULL,
    created_at bigint NOT NULL,
    expiry bigint NOT NULL,
    price numeric(36,2),
    restricted_to bigint,
    activated_until bigint,
    activated_by bigint,
    used_at bigint
);
CREATE UNIQUE INDEX IF NOT EXISTS kill_rights_unused_pair ON game.kill_rights (from_id, to_id) WHERE used_at IS NULL;
CREATE INDEX IF NOT EXISTS kill_rights_unused_target_idx ON game.kill_rights (to_id) WHERE used_at IS NULL;

-- NPC bounty pools awaiting the per-character payout deadline (dao/npc_bounties.rs).
-- One unpaid batch per character; rows carry the source system's absolute totals.
CREATE TABLE IF NOT EXISTS game.npc_bounty_pools (
    character_id bigint NOT NULL,
    system_id bigint NOT NULL,
    batch_started_at bigint NOT NULL,
    due_at bigint NOT NULL,
    amount numeric(36,2) NOT NULL,
    kill_count bigint NOT NULL,
    PRIMARY KEY (character_id, system_id),
    CHECK (amount >= 0),
    CHECK (kill_count >= 0),
    CHECK (batch_started_at > 0 AND due_at > batch_started_at)
);
CREATE INDEX IF NOT EXISTS npc_bounty_pools_system_idx ON game.npc_bounty_pools (system_id, character_id);
-- dao/npc_bounties: one-time generation cutover. Old unpaid kills keep their count
-- as legacy rights; new kills store a frozen finite log, with NULL meaning a full gain.
ALTER TABLE game.npc_bounty_pools ADD COLUMN IF NOT EXISTS legacy_kill_count bigint;
ALTER TABLE game.npc_bounty_pools ADD COLUMN IF NOT EXISTS security_gain_log double precision DEFAULT 0;
UPDATE game.npc_bounty_pools SET legacy_kill_count = kill_count WHERE legacy_kill_count IS NULL;
ALTER TABLE game.npc_bounty_pools ALTER COLUMN legacy_kill_count SET DEFAULT 0;
ALTER TABLE game.npc_bounty_pools ALTER COLUMN legacy_kill_count SET NOT NULL;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.npc_bounty_pools'::regclass AND conname = 'npc_bounty_pools_legacy_count_check') THEN
        ALTER TABLE game.npc_bounty_pools ADD CONSTRAINT npc_bounty_pools_legacy_count_check
            CHECK (legacy_kill_count >= 0 AND legacy_kill_count <= kill_count);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.npc_bounty_pools'::regclass AND conname = 'npc_bounty_pools_security_gain_check') THEN
        ALTER TABLE game.npc_bounty_pools ADD CONSTRAINT npc_bounty_pools_security_gain_check
            CHECK (security_gain_log IS NULL OR (security_gain_log >= 0 AND security_gain_log < 'Infinity'::double precision));
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.npc_bounty_pools'::regclass AND conname = 'npc_bounty_pools_legacy_gain_check') THEN
        ALTER TABLE game.npc_bounty_pools ADD CONSTRAINT npc_bounty_pools_legacy_gain_check
            CHECK (kill_count > legacy_kill_count OR security_gain_log IS NOT NULL AND security_gain_log = 0);
    END IF;
END $$;


-- Corporate contract ownership and captured custody (dao/contracts).
-- Defaults: 1000 is the client's master wallet key (appConst accountingKeyCash, ACCOUNT_CASH in consts.rs); 4 is the station hangar flag (inventorycommon const flagHangar, FLAG_HANGAR).
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS for_corp boolean NOT NULL DEFAULT false;
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS issuer_wallet_key integer NOT NULL DEFAULT 1000;
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS acceptor_wallet_key integer NOT NULL DEFAULT 1000;
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS issuer_hangar_flag integer NOT NULL DEFAULT 4;
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS issuer_source_location bigint;
UPDATE game.contracts SET issuer_source_location = start_station_id WHERE issuer_source_location IS NULL;
ALTER TABLE game.contracts ALTER COLUMN issuer_source_location SET NOT NULL;
-- dao/contracts: paid listing deposit and creation-time auction tax snapshot.
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS paid_deposit double precision NOT NULL DEFAULT 0.0;
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS auction_tax_rate double precision NOT NULL DEFAULT 0.0;
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS auction_tax_maximum double precision NOT NULL DEFAULT 0.0;
ALTER TABLE game.contract_bids ADD COLUMN IF NOT EXISTS wallet_key integer NOT NULL DEFAULT 1000;

-- dao/contracts: preserve legacy values, rounding once to the exact cent storage grid.
-- Guard each conversion so schema replay never rewrites already-exact money.
DO $$
DECLARE money_column text;
BEGIN
    FOREACH money_column IN ARRAY ARRAY['price', 'reward', 'collateral', 'paid_deposit', 'auction_tax_maximum']
    LOOP
        IF EXISTS (SELECT 1 FROM information_schema.columns c
                   WHERE c.table_schema = 'game' AND c.table_name = 'contracts'
                     AND c.column_name = money_column AND c.data_type = 'double precision') THEN
            EXECUTE format('ALTER TABLE game.contracts ALTER COLUMN %I TYPE numeric(36,2) USING round(%I::numeric, 2)', money_column, money_column);
        END IF;
    END LOOP;
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'game' AND table_name = 'contract_bids'
                 AND column_name = 'amount' AND data_type = 'double precision') THEN
        ALTER TABLE game.contract_bids ALTER COLUMN amount TYPE numeric(36,2) USING round(amount::numeric, 2);
    END IF;
END $$;
-- The old floating rate is retained only as migration input for existing listings.
ALTER TABLE game.contracts ADD COLUMN IF NOT EXISTS auction_tax_rate_millionths numeric(36,0);
UPDATE game.contracts SET auction_tax_rate_millionths = round(auction_tax_rate::numeric * 1000000)
WHERE auction_tax_rate_millionths IS NULL;
ALTER TABLE game.contracts ALTER COLUMN auction_tax_rate_millionths SET DEFAULT 0;
ALTER TABLE game.contracts ALTER COLUMN auction_tax_rate_millionths SET NOT NULL;

-- dao/wars and dao/killmails/wars: durable mutual wars and immutable kill classification.
ALTER TABLE game.killmails ADD COLUMN IF NOT EXISTS victim_alliance_id bigint;
ALTER TABLE game.killmails ADD COLUMN IF NOT EXISTS final_alliance_id bigint;

CREATE TABLE IF NOT EXISTS game.wars (
    war_id bigserial PRIMARY KEY,
    declared_by bigint NOT NULL,
    against bigint NOT NULL,
    declared_at bigint NOT NULL,
    starts_at bigint NOT NULL,
    state text NOT NULL CHECK (state IN ('pending', 'active', 'cooldown', 'ended')),
    retracted_at bigint,
    retracted_by bigint,
    finishes_at bigint,
    CHECK (declared_by <> against),
    CHECK (starts_at > declared_at),
    CHECK ((state IN ('pending', 'active') AND retracted_at IS NULL AND retracted_by IS NULL AND finishes_at IS NULL)
        OR (state IN ('cooldown', 'ended') AND retracted_at IS NOT NULL AND retracted_by IS NOT NULL
            AND finishes_at IS NOT NULL AND retracted_by IN (declared_by, against) AND finishes_at > retracted_at))
);
CREATE UNIQUE INDEX IF NOT EXISTS wars_ongoing_pair_idx
    ON game.wars (LEAST(declared_by, against), GREATEST(declared_by, against))
    WHERE state <> 'ended';
CREATE INDEX IF NOT EXISTS wars_declared_by_idx ON game.wars (declared_by, war_id);
CREATE INDEX IF NOT EXISTS wars_against_idx ON game.wars (against, war_id);

CREATE TABLE IF NOT EXISTS game.war_invite_settings (
    owner_id bigint PRIMARY KEY,
    blocked boolean NOT NULL DEFAULT false
);
CREATE TABLE IF NOT EXISTS game.war_invites (
    from_owner bigint NOT NULL,
    to_owner bigint NOT NULL,
    sent_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    PRIMARY KEY (from_owner, to_owner),
    CHECK (from_owner <> to_owner AND expires_at > sent_at)
);
CREATE INDEX IF NOT EXISTS war_invites_to_owner_idx ON game.war_invites (to_owner);

CREATE TABLE IF NOT EXISTS game.killmail_wars (
    kill_id bigint NOT NULL REFERENCES game.killmails (kill_id),
    war_id bigint NOT NULL REFERENCES game.wars (war_id),
    attacker_side bigint NOT NULL,
    defender_side bigint NOT NULL,
    PRIMARY KEY (kill_id, war_id),
    CHECK (attacker_side <> defender_side)
);
CREATE INDEX IF NOT EXISTS killmail_wars_war_idx ON game.killmail_wars (war_id, kill_id DESC);

-- Client alert and crash telemetry (dao/client_errors.rs).
CREATE TABLE IF NOT EXISTS game.client_errors (
    error_id bigserial PRIMARY KEY,
    stack_hash bigint NOT NULL UNIQUE,
    stack_key text NOT NULL,
    mode text NOT NULL,
    log_mode char(1) NOT NULL CHECK (log_mode IN ('B', 'D')),
    first_user_id bigint,
    first_char_id bigint,
    traceback text NOT NULL,
    first_seen timestamptz NOT NULL DEFAULT now(),
    last_seen timestamptz NOT NULL DEFAULT now(),
    occurrences bigint NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS game.client_error_reports (
    report_id bigserial PRIMARY KEY,
    error_id bigint NOT NULL REFERENCES game.client_errors,
    user_id bigint,
    char_id bigint,
    count bigint NOT NULL,
    reported_at timestamptz NOT NULL,
    arguments text
);
CREATE TABLE IF NOT EXISTS game.client_crashes (
    crash_id bigserial PRIMARY KEY,
    user_id bigint,
    char_id bigint,
    received_at timestamptz NOT NULL DEFAULT now(),
    crash text NOT NULL
);

-- Durable progress journal and consumer receipts (dao/progress).
CREATE TABLE IF NOT EXISTS game.progress_events (
    event_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    source_namespace text NOT NULL,
    source_key text NOT NULL,
    schema_version integer NOT NULL,
    kind text NOT NULL,
    occurred_at bigint NOT NULL,
    recorded_at bigint NOT NULL,
    payload jsonb NOT NULL,
    context jsonb NOT NULL,
    causation text,
    origin text NOT NULL,
    ordinal bigint NOT NULL,
    subject_character_id bigint,
    UNIQUE (source_namespace, source_key)
);

-- One-time handoff from process-local exploration IDs to durable sequence values.
-- Retired identities with no surviving row or journal cannot be reconstructed.
CREATE TABLE IF NOT EXISTS game.exploration_identity_cutover_complete (
    singleton boolean PRIMARY KEY CHECK (singleton)
);
DO $$
DECLARE
    claimed boolean;
    high_water bigint;
BEGIN
    INSERT INTO game.exploration_identity_cutover_complete (singleton) VALUES (true)
        ON CONFLICT DO NOTHING RETURNING singleton INTO claimed;
    IF claimed THEN
        SELECT GREATEST(
            (SELECT last_value FROM game.exploration_site_seq),
            (SELECT max(site_id) FROM game.exploration_sites),
            (SELECT max(wh_other) FROM game.exploration_sites),
            (SELECT max(site_id) FROM game.exploration_scanned),
            (SELECT max(CASE WHEN value ~ '^[0-9]{1,19}$' THEN
                CASE WHEN value::numeric <= 9223372036854775807 THEN value::bigint END
             END)
             FROM (
                 -- The journal's event kind selects the domain. A flattened
                 -- terminal's own `kind` is its site class, not a discriminator.
                 SELECT COALESCE(payload->kind->>'site_id', payload->>'site_id') AS value
                 FROM game.progress_events
                 WHERE kind IN ('ExplorationSiteEntered', 'ExplorationSiteCompleted',
                                'SignatureResolved', 'ContainerHacked')
             ) AS historical_sites)
        ) INTO high_water;
        PERFORM setval('game.exploration_site_seq', high_water, true);
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS game.progress_subscriptions (
    consumer_key text PRIMARY KEY,
    generation bigint NOT NULL,
    activated_at bigint NOT NULL,
    version integer NOT NULL,
    enabled boolean NOT NULL
);
CREATE TABLE IF NOT EXISTS game.progress_subscription_kinds (
    consumer_key text NOT NULL REFERENCES game.progress_subscriptions,
    kind text NOT NULL,
    PRIMARY KEY (consumer_key, kind)
);
CREATE TABLE IF NOT EXISTS game.progress_deliveries (
    consumer_key text NOT NULL REFERENCES game.progress_subscriptions,
    event_id uuid NOT NULL REFERENCES game.progress_events,
    state text NOT NULL CHECK (state IN ('pending', 'applied', 'terminal')),
    applied_at bigint,
    next_attempt_at bigint NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    permanent_rejections integer NOT NULL DEFAULT 0,
    terminal_at bigint,
    last_error text,
    subject_character_id bigint,
    PRIMARY KEY (consumer_key, event_id)
);
ALTER TABLE game.progress_deliveries ADD COLUMN IF NOT EXISTS permanent_rejections integer NOT NULL DEFAULT 0;
ALTER TABLE game.progress_deliveries ADD COLUMN IF NOT EXISTS terminal_at bigint;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.progress_deliveries'::regclass AND conname = 'progress_deliveries_state_check' AND pg_get_constraintdef(oid) NOT LIKE '%terminal%') THEN
        ALTER TABLE game.progress_deliveries DROP CONSTRAINT progress_deliveries_state_check;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.progress_deliveries'::regclass AND conname = 'progress_deliveries_state_check') THEN
        ALTER TABLE game.progress_deliveries ADD CONSTRAINT progress_deliveries_state_check CHECK (state IN ('pending', 'applied', 'terminal'));
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS progress_deliveries_subject_pending
    ON game.progress_deliveries (consumer_key, subject_character_id, state, next_attempt_at, event_id);
CREATE INDEX IF NOT EXISTS progress_deliveries_due
    ON game.progress_deliveries (next_attempt_at, consumer_key, event_id) WHERE state = 'pending';
-- Development-index replay over the canonical journal (dao/progress/sovereignty).
-- The expression index keys the three fact kinds by solar system; the CASE only
-- casts text that already validated as an unsigned bigint within range, so
-- unrelated historical JSON values can never fail indexing or replay scans.
CREATE INDEX IF NOT EXISTS progress_deliveries_applied_idx
    ON game.progress_deliveries (consumer_key, event_id) WHERE state = 'applied';
CREATE INDEX IF NOT EXISTS progress_deliveries_event_idx ON game.progress_deliveries (event_id);
-- Complete corporation-project pending-source discovery, including terminal receipts.
CREATE INDEX IF NOT EXISTS progress_events_corporation_project_idx
    ON game.progress_events ((context->>'corporation_id'),event_id);
CREATE INDEX IF NOT EXISTS progress_deliveries_unapplied_consumer_idx
    ON game.progress_deliveries (consumer_key,event_id) WHERE state<>'applied';
CREATE INDEX IF NOT EXISTS progress_events_development_system_idx ON game.progress_events (
    (CASE
        WHEN kind = 'NpcDestroyed' AND payload->'NpcDestroyed'->>'system_id' ~ '^[0-9]{1,19}$' THEN CASE WHEN (payload->'NpcDestroyed'->>'system_id')::numeric <= 9223372036854775807 THEN (payload->'NpcDestroyed'->>'system_id')::bigint END
        WHEN kind IN ('OreMined', 'GasHarvested') AND context->>'system_id' ~ '^[0-9]{1,19}$' THEN CASE WHEN (context->>'system_id')::numeric <= 9223372036854775807 THEN (context->>'system_id')::bigint END
    END),
    occurred_at,
    event_id
) WHERE kind IN ('NpcDestroyed', 'OreMined', 'GasHarvested');
-- End of durable progress journal and consumer receipts (dao/progress).

-- Durable loss identity (dao/combat.rs).
ALTER TABLE game.killmails ADD COLUMN IF NOT EXISTS victim_item_id BIGINT;
CREATE UNIQUE INDEX IF NOT EXISTS killmails_victim_item_id_unique ON game.killmails(victim_item_id) WHERE victim_item_id IS NOT NULL;

-- Corporation project funding, contribution rights and immutable source receipts (dao/projects).
CREATE TABLE IF NOT EXISTS game.corporation_projects (
    project_id uuid PRIMARY KEY,
    corporation_id bigint NOT NULL REFERENCES game.corporations,
    creator_id bigint NOT NULL REFERENCES game.characters,
    application bytea NOT NULL CHECK (octet_length(application)=16),
    draft jsonb NOT NULL,
    namespace text NOT NULL,
    version text NOT NULL,
    created_at bigint NOT NULL,
    deadline bigint,
    finished_at bigint,
    status text NOT NULL CHECK (status IN ('active','closed','completed','expired','deleted')),
    target numeric(20,0) NOT NULL CHECK (target BETWEEN 1 AND 18446744073709551615),
    progress numeric(20,0) NOT NULL DEFAULT 0 CHECK (progress BETWEEN 0 AND target),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision>=0),
    FOREIGN KEY(namespace,version) REFERENCES game.lua_content_versions(namespace,version) ON DELETE RESTRICT,
    CHECK ((status='active')=(finished_at IS NULL)),
    CHECK (status<>'completed' OR progress=target)
);
CREATE INDEX IF NOT EXISTS corporation_projects_active ON game.corporation_projects(corporation_id,project_id) WHERE status='active';
CREATE INDEX IF NOT EXISTS corporation_projects_history ON game.corporation_projects(corporation_id,created_at DESC,project_id DESC);
CREATE INDEX IF NOT EXISTS corporation_projects_create_replay ON game.corporation_projects(creator_id,application,created_at DESC);
CREATE TABLE IF NOT EXISTS game.corporation_project_pools (
    project_id uuid NOT NULL REFERENCES game.corporation_projects,
    pool_index integer NOT NULL CHECK (pool_index>=0),
    asset_id uuid NOT NULL UNIQUE,
    rate_nanos numeric(38,0) NOT NULL CHECK (rate_nanos>=0),
    funding_key integer NOT NULL,
    reserved numeric(36,2) NOT NULL CHECK (reserved>=0),
    allocated numeric(36,2) NOT NULL DEFAULT 0 CHECK (allocated>=0),
    paid numeric(36,2) NOT NULL DEFAULT 0 CHECK (paid>=0),
    refunded numeric(36,2) NOT NULL DEFAULT 0 CHECK (refunded>=0),
    PRIMARY KEY(project_id,pool_index),
    CHECK (paid<=allocated AND allocated+refunded<=reserved)
);
CREATE TABLE IF NOT EXISTS game.corporation_project_participants (
    project_id uuid NOT NULL REFERENCES game.corporation_projects,
    character_id bigint NOT NULL REFERENCES game.characters,
    progress numeric(20,0) NOT NULL CHECK (progress BETWEEN 0 AND 18446744073709551615),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision>=0),
    -- Fractional contribution belongs to this actor: coefficient * 2^exponent / 25.
    remainder_coefficient text NOT NULL DEFAULT '0',
    remainder_exponent smallint NOT NULL DEFAULT 0,
    CHECK ((remainder_coefficient='0' AND remainder_exponent=0) OR
           (remainder_coefficient ~ '^[1-9][0-9]*$' AND remainder_coefficient ~ '[13579]$' AND length(remainder_coefficient)<=651
            AND remainder_exponent BETWEEN -2148 AND 4
            AND remainder_coefficient::numeric<25*power(2::numeric,-remainder_exponent))),
    PRIMARY KEY(project_id,character_id)
);
CREATE TABLE IF NOT EXISTS game.corporation_project_entitlements (
    project_id uuid NOT NULL,
    pool_index integer NOT NULL,
    character_id bigint NOT NULL,
    earned numeric(36,2) NOT NULL CHECK (earned>=0),
    paid numeric(36,2) NOT NULL DEFAULT 0 CHECK (paid>=0 AND paid<=earned),
    redeemed_units numeric(20,0) NOT NULL DEFAULT 0 CHECK (redeemed_units BETWEEN 0 AND 18446744073709551615),
    PRIMARY KEY(project_id,pool_index,character_id),
    FOREIGN KEY(project_id,pool_index) REFERENCES game.corporation_project_pools,
    FOREIGN KEY(project_id,character_id) REFERENCES game.corporation_project_participants
);
CREATE INDEX IF NOT EXISTS corporation_project_entitlements_actor ON game.corporation_project_entitlements(character_id,project_id);
CREATE TABLE IF NOT EXISTS game.corporation_project_receipts (
    project_id uuid NOT NULL REFERENCES game.corporation_projects,
    source_key text NOT NULL,
    character_id bigint NOT NULL REFERENCES game.characters,
    units numeric(20,0) NOT NULL CHECK (units BETWEEN 0 AND 18446744073709551615),
    accepted_at bigint NOT NULL,
    PRIMARY KEY(project_id,source_key)
);
-- Freelance extension of the funded project engine (dao/projects/freelance).
CREATE TABLE IF NOT EXISTS game.freelance_projects (
    project_id uuid PRIMARY KEY REFERENCES game.corporation_projects,
    draft jsonb NOT NULL,
    acl_id bigint,
    acl_deleted boolean NOT NULL DEFAULT false,
    minimum_age bigint CHECK (minimum_age>=0),
    maximum_age bigint CHECK (maximum_age>=0),
    max_committed bigint NOT NULL CHECK (max_committed>0),
    base_fee numeric(36,2) NOT NULL CHECK (base_fee>=0),
    broadcast_fee numeric(36,2) NOT NULL CHECK (broadcast_fee>=0),
    CHECK (minimum_age IS NULL OR maximum_age IS NULL OR minimum_age<=maximum_age),
    CHECK (NOT acl_deleted OR acl_id IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS freelance_projects_acl ON game.freelance_projects(acl_id) WHERE acl_id IS NOT NULL AND NOT acl_deleted;
CREATE TABLE IF NOT EXISTS game.freelance_project_broadcasts (
    project_id uuid NOT NULL REFERENCES game.freelance_projects,
    solar_system_id bigint NOT NULL,
    PRIMARY KEY(project_id,solar_system_id)
);
CREATE INDEX IF NOT EXISTS freelance_project_broadcast_system ON game.freelance_project_broadcasts(solar_system_id,project_id);
CREATE TABLE IF NOT EXISTS game.freelance_project_participation (
    project_id uuid NOT NULL REFERENCES game.freelance_projects,
    character_id bigint NOT NULL REFERENCES game.characters,
    state text NOT NULL CHECK (state IN ('committed','resigned','kicked')),
    epoch bigint NOT NULL CHECK (epoch>0),
    joined_at bigint NOT NULL,
    left_at bigint,
    PRIMARY KEY(project_id,character_id),
    CHECK ((state='committed')=(left_at IS NULL)),
    CHECK (left_at IS NULL OR left_at>=joined_at)
);
CREATE INDEX IF NOT EXISTS freelance_project_participation_actor ON game.freelance_project_participation(character_id,project_id) WHERE state='committed';
CREATE TABLE IF NOT EXISTS game.freelance_project_intervals (
    project_id uuid NOT NULL,
    character_id bigint NOT NULL,
    epoch bigint NOT NULL CHECK (epoch>0),
    joined_at bigint NOT NULL,
    left_at bigint CHECK (left_at>=joined_at),
    PRIMARY KEY(project_id,character_id,epoch),
    FOREIGN KEY(project_id,character_id) REFERENCES game.freelance_project_participation
);
-- Persistent inaccessible station escrow, settled by the existing durable scheduler.
CREATE TABLE IF NOT EXISTS game.freelance_project_deliveries (
    delivery_id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES game.freelance_projects(project_id),
    character_id bigint NOT NULL,
    owner_id bigint NOT NULL,
    source_item_id bigint NOT NULL,
    source_location bigint NOT NULL,
    source_flag integer NOT NULL,
    station_id bigint NOT NULL,
    escrow_location bigint NOT NULL UNIQUE,
    escrow_item_id bigint NOT NULL,
    type_id integer NOT NULL,
    requested bigint NOT NULL CHECK(requested>0 AND requested<=4294967295),
    accepted bigint NOT NULL DEFAULT 0,
    returned bigint NOT NULL DEFAULT 0,
    participation_epoch bigint NOT NULL,
    status text NOT NULL CHECK(status IN('escrowed','succeeded','failed')),
    created_at bigint NOT NULL,
    settled_at bigint,
    CHECK(accepted>=0 AND returned>=0 AND accepted+returned<=requested),
    CHECK((status='escrowed' AND accepted=0 AND returned=0 AND settled_at IS NULL)
       OR (status<>'escrowed' AND accepted+returned=requested AND settled_at IS NOT NULL)),
    CHECK(status<>'failed' OR accepted=0),
    CHECK(status<>'succeeded' OR accepted>0)
);
CREATE UNIQUE INDEX IF NOT EXISTS freelance_delivery_active_item_idx ON game.freelance_project_deliveries(escrow_item_id) WHERE status='escrowed';
CREATE INDEX IF NOT EXISTS freelance_delivery_project_pending_idx ON game.freelance_project_deliveries(project_id) WHERE status='escrowed';

-- Frozen daily-goal assignments and settlement receipts (dao/daily_goals).
CREATE TABLE IF NOT EXISTS game.daily_goal_periods (
    character_id bigint NOT NULL REFERENCES game.characters,
    kind text NOT NULL CHECK (kind IN ('day', 'month')),
    period_start bigint NOT NULL,
    period_end bigint NOT NULL CHECK (period_end > period_start),
    assigned_at bigint NOT NULL,
    generation bigint NOT NULL CHECK (generation >= 0),
    namespace text NOT NULL,
    version text NOT NULL,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    PRIMARY KEY (character_id, kind, period_start),
    UNIQUE (character_id, kind, period_start, period_end, namespace, version),
    FOREIGN KEY (namespace, version) REFERENCES game.lua_content_versions(namespace, version)
);
CREATE TABLE IF NOT EXISTS game.daily_goal_instances (
    goal_id uuid PRIMARY KEY,
    character_id bigint NOT NULL,
    kind text NOT NULL,
    period_start bigint NOT NULL,
    period_end bigint NOT NULL CHECK (period_end > period_start),
    slot_key text NOT NULL CHECK (slot_key <> ''),
    generation bigint NOT NULL CHECK (generation >= 0),
    namespace text NOT NULL,
    version text NOT NULL,
    category text NOT NULL CHECK (category IN ('ordinary', 'bonus', 'month')),
    definition jsonb NOT NULL,
    target numeric(20,0) NOT NULL CHECK (target BETWEEN 1 AND 18446744073709551615),
    progress numeric(20,0) NOT NULL DEFAULT 0 CHECK (progress BETWEEN 0 AND target),
    -- IEEE binary64's minimum quantum is 2^-1074; fractional coefficients are strictly below 2^-exponent.
    remainder_coefficient text NOT NULL DEFAULT '0' CHECK (length(remainder_coefficient) BETWEEN 1 AND 651 AND remainder_coefficient ~ '^(0|[1-9][0-9]*[13579]|[13579])$'),
    remainder_exponent smallint NOT NULL DEFAULT 0,
    completed_at bigint,
    earned_omega boolean NOT NULL DEFAULT false,
    paid boolean NOT NULL DEFAULT false,
    voided_at bigint,
    has_unclaimed boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    FOREIGN KEY (character_id, kind, period_start, period_end, namespace, version) REFERENCES game.daily_goal_periods(character_id, kind, period_start, period_end, namespace, version),
    FOREIGN KEY (namespace, version) REFERENCES game.lua_content_versions(namespace, version),
    UNIQUE (character_id, kind, period_start, slot_key, generation),
    CHECK ((remainder_coefficient = '0' AND remainder_exponent = 0) OR
           (remainder_coefficient <> '0' AND remainder_exponent BETWEEN -1074 AND -1
            AND remainder_coefficient::numeric < power(2::numeric, -remainder_exponent))),
    CHECK (progress <> target OR remainder_coefficient = '0'),
    CHECK ((completed_at IS NOT NULL) = (progress = target)),
    CHECK (completed_at IS NOT NULL OR (NOT earned_omega AND NOT paid AND NOT has_unclaimed))
);
CREATE INDEX IF NOT EXISTS daily_goal_instances_history ON game.daily_goal_instances
    (character_id, completed_at DESC, goal_id DESC) WHERE has_unclaimed AND completed_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS daily_goal_instances_period ON game.daily_goal_instances
    (character_id, kind, period_start, category, goal_id);
CREATE TABLE IF NOT EXISTS game.daily_goal_rewards (
    goal_id uuid NOT NULL REFERENCES game.daily_goal_instances,
    reward_index integer NOT NULL CHECK (reward_index >= 0),
    asset_id uuid NOT NULL UNIQUE,
    unit text NOT NULL CHECK (unit IN ('isk', 'lp', 'sp', 'item', 'plex')),
    amount_isk numeric(36,2),
    amount_units numeric,
    issuer_id bigint,
    type_id integer,
    omega_required boolean NOT NULL,
    earned boolean NOT NULL DEFAULT false,
    claimed_at bigint,
    location_id bigint,
    item_id bigint,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    PRIMARY KEY (goal_id, reward_index),
    CHECK (amount_isk IS NULL OR amount_isk > 0),
    CHECK (amount_units IS NULL OR (amount_units BETWEEN 1 AND 18446744073709551615 AND amount_units = trunc(amount_units))),
    CHECK (unit <> 'lp' OR amount_units <= 9223372036854775807),
    CHECK (unit <> 'sp' OR amount_units <= 4294967295),
    CHECK (unit <> 'item' OR amount_units <= 2147483647),
    -- Public PLEX balance is signed 64-bit hundredths.
    CHECK (unit <> 'plex' OR amount_units <= 92233720368547758),
    CHECK ((unit = 'isk' AND amount_isk IS NOT NULL AND amount_units IS NULL AND issuer_id IS NULL AND type_id IS NULL)
        OR (unit = 'lp' AND amount_isk IS NULL AND amount_units IS NOT NULL AND issuer_id IS NOT NULL AND type_id IS NULL)
        OR (unit IN ('sp', 'plex') AND amount_isk IS NULL AND amount_units IS NOT NULL AND issuer_id IS NULL AND type_id IS NULL)
        OR (unit = 'item' AND amount_isk IS NULL AND amount_units IS NOT NULL AND issuer_id IS NULL AND type_id IS NOT NULL)),
    CHECK (claimed_at IS NULL OR earned),
    CHECK ((location_id IS NULL AND item_id IS NULL) OR (unit = 'item' AND claimed_at IS NOT NULL AND location_id IS NOT NULL AND item_id IS NOT NULL))
);
ALTER TABLE game.daily_goal_rewards ADD COLUMN IF NOT EXISTS plex_reference bigint;
CREATE UNIQUE INDEX IF NOT EXISTS daily_goal_rewards_plex_reference_idx ON game.daily_goal_rewards (plex_reference) WHERE plex_reference IS NOT NULL;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.daily_goal_rewards'::regclass AND conname = 'daily_goal_rewards_plex_reference_shape') THEN
        ALTER TABLE game.daily_goal_rewards ADD CONSTRAINT daily_goal_rewards_plex_reference_shape
            CHECK (plex_reference IS NULL OR (plex_reference > 0 AND unit = 'plex' AND claimed_at IS NOT NULL));
    END IF;
END $$;
-- Daily rewards use protobuf Currency int64 units and two-decimal ISK.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.daily_goal_rewards'::regclass AND conname = 'daily_goal_rewards_isk_wire_bound') THEN
        ALTER TABLE game.daily_goal_rewards ADD CONSTRAINT daily_goal_rewards_isk_wire_bound
            CHECK (amount_isk IS NULL OR amount_isk <= 9223372036854775807.99);
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS game.daily_goal_payments (
    goal_id uuid PRIMARY KEY REFERENCES game.daily_goal_instances,
    character_id bigint NOT NULL REFERENCES game.characters,
    day_start bigint NOT NULL,
    ordinal smallint NOT NULL CHECK (ordinal IN (1, 2)),
    issuer_id bigint NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    paid_at bigint NOT NULL,
    UNIQUE (character_id, day_start, ordinal)
);
CREATE TABLE IF NOT EXISTS game.daily_goal_admin_audit (
    audit_id uuid PRIMARY KEY,
    actor_id bigint NOT NULL REFERENCES game.characters,
    subject_id bigint NOT NULL REFERENCES game.characters,
    goal_id uuid NOT NULL REFERENCES game.daily_goal_instances,
    operation text NOT NULL,
    payload jsonb NOT NULL,
    before_state jsonb NOT NULL,
    after_state jsonb NOT NULL,
    recorded_at bigint NOT NULL
);

ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS escrow numeric(36,2) NOT NULL DEFAULT 0;

-- dao/market: reject unrepresentable legacy amounts before numeric typmods can round them. The check and conversion run only while a column is not yet numeric(36,2).
DO $$
DECLARE
    col record;
    invalid boolean;
BEGIN
    FOR col IN SELECT * FROM (VALUES
        ('market_orders', 'price'), ('market_orders', 'escrow'),
        ('market_order_history', 'price'), ('market_order_history', 'escrow'),
        ('market_transactions', 'price')
    ) AS columns(table_name, column_name)
    LOOP
        IF EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'game' AND table_name = col.table_name
                     AND column_name = col.column_name
                     AND (data_type <> 'numeric' OR numeric_precision IS DISTINCT FROM 36 OR numeric_scale IS DISTINCT FROM 2)) THEN
            EXECUTE format(
                'SELECT EXISTS (SELECT 1 FROM game.%I WHERE %I::text IN (''NaN'', ''Infinity'', ''-Infinity'')
                  OR CASE WHEN %I::text NOT IN (''NaN'', ''Infinity'', ''-Infinity'') THEN
                    %I::text::numeric < 0 OR %I::text::numeric >= 1e34::numeric
                    OR %I::text::numeric <> trunc(%I::text::numeric, 2)
                  ELSE false END)',
                col.table_name, col.column_name, col.column_name, col.column_name,
                col.column_name, col.column_name, col.column_name) INTO invalid;
            IF invalid THEN
                RAISE EXCEPTION 'invalid legacy market amount %.%', col.table_name, col.column_name;
            END IF;
            EXECUTE format('ALTER TABLE game.%I ALTER COLUMN %I TYPE numeric(36,2) USING %I::text::numeric',
                           col.table_name, col.column_name, col.column_name);
        END IF;
    END LOOP;
END $$;

ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS market_scope smallint NOT NULL DEFAULT 0;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS vault_user_id bigint;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS plex_escrow bigint NOT NULL DEFAULT 0;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS created_at bigint;
ALTER TABLE game.market_orders ADD COLUMN IF NOT EXISTS expires_at bigint;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS market_scope smallint NOT NULL DEFAULT 0;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS vault_user_id bigint;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS plex_escrow bigint NOT NULL DEFAULT 0;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS created_at bigint;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS expires_at bigint;
ALTER TABLE game.market_order_history ADD COLUMN IF NOT EXISTS close_reason text;
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS market_scope smallint NOT NULL DEFAULT 0;
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS buy_order_id bigint;
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS sell_order_id bigint;
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS buyer_vault_user_id bigint;
ALTER TABLE game.market_transactions ADD COLUMN IF NOT EXISTS seller_vault_user_id bigint;
-- dao/items, market, contracts, store and fitting: widen existing quantities once.
DO $$
DECLARE
    col record;
    tab text;
    quantity_column text;
    quantity_type text;
BEGIN
    FOR col IN SELECT * FROM (VALUES
        ('items', 'quantity'), ('market_transactions', 'quantity'),
        ('contract_items', 'quantity'), ('store_purchases', 'quantity'),
        ('redeem_tokens', 'quantity'), ('module_charges', 'quantity'),
        ('pending_reloads', 'quantity')
    ) AS columns(table_name, column_name)
    LOOP
        IF EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'game' AND table_name = col.table_name
                     AND column_name = col.column_name AND data_type = 'integer') THEN
            EXECUTE format('ALTER TABLE game.%I ALTER COLUMN %I TYPE bigint', col.table_name, col.column_name);
        ELSIF NOT EXISTS (SELECT 1 FROM information_schema.columns
                          WHERE table_schema = 'game' AND table_name = col.table_name
                            AND column_name = col.column_name AND data_type = 'bigint') THEN
            RAISE EXCEPTION 'unsupported quantity column game.%.%', col.table_name, col.column_name;
        END IF;
    END LOOP;
    FOREACH tab IN ARRAY ARRAY['market_orders', 'market_order_history'] LOOP
        FOREACH quantity_column IN ARRAY ARRAY['vol_entered', 'vol_remaining', 'min_volume', 'plex_escrow'] LOOP
            SELECT data_type INTO quantity_type FROM information_schema.columns
            WHERE table_schema = 'game' AND table_name = tab AND column_name = quantity_column;
            IF quantity_type IS NULL OR quantity_type NOT IN ('integer', 'bigint') THEN
                RAISE EXCEPTION 'unsupported quantity column game.%.%', tab, quantity_column;
            END IF;
        END LOOP;
        IF EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'game' AND table_name = tab
                     AND column_name IN ('vol_entered', 'vol_remaining', 'min_volume', 'plex_escrow')
                     AND data_type = 'integer') THEN
            EXECUTE format('ALTER TABLE game.%I ALTER COLUMN vol_entered TYPE bigint, ALTER COLUMN vol_remaining TYPE bigint, ALTER COLUMN min_volume TYPE bigint, ALTER COLUMN plex_escrow TYPE bigint', tab);
        END IF;
    END LOOP;
END $$;

CREATE TABLE IF NOT EXISTS game.market_book_versions (
    market_scope smallint NOT NULL,
    type_id integer NOT NULL,
    region_key bigint NOT NULL,
    revision bigint NOT NULL,
    changed_at bigint NOT NULL,
    PRIMARY KEY (market_scope, type_id, region_key)
);
CREATE TABLE IF NOT EXISTS game.market_legacy_npc_backup (
    order_id bigint PRIMARY KEY,
    row_data jsonb NOT NULL
);

-- Completion marker written by dao/market/migration after the data cutover.
CREATE TABLE IF NOT EXISTS game.market_cutover_complete (
    singleton boolean PRIMARY KEY CHECK (singleton)
);
CREATE INDEX IF NOT EXISTS market_orders_scope_book_idx ON game.market_orders (market_scope, type_id, region_id, bid, price, order_id);
CREATE INDEX IF NOT EXISTS market_orders_scope_expiry_idx ON game.market_orders (market_scope, type_id, expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS market_transactions_scope_history_idx ON game.market_transactions (market_scope, type_id, date);
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.market_orders'::regclass AND conname = 'market_orders_scope_check') THEN
        ALTER TABLE game.market_orders ADD CONSTRAINT market_orders_scope_check CHECK (
            (market_scope = 0 AND vault_user_id IS NULL AND plex_escrow = 0)
            OR (market_scope = 1 AND char_id IS NOT NULL AND created_at IS NOT NULL AND expires_at IS NOT NULL AND expires_at > created_at
                AND vol_entered > 0 AND vol_remaining > 0 AND vol_remaining <= vol_entered
                AND min_volume > 0 AND min_volume <= vol_entered AND price > 0
                AND ((corporation_id IS NULL AND vault_user_id IS NOT NULL)
                     OR (corporation_id IS NOT NULL AND vault_user_id IS NULL))
                AND ((bid AND plex_escrow = 0 AND escrow = price * vol_remaining)
                     OR (NOT bid AND plex_escrow = vol_remaining AND escrow = 0)))
        );
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.market_order_history'::regclass AND conname = 'market_order_history_scope_check') THEN
        ALTER TABLE game.market_order_history ADD CONSTRAINT market_order_history_scope_check CHECK (market_scope IN (0, 1));
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'game.market_transactions'::regclass AND conname = 'market_transactions_scope_check') THEN
        ALTER TABLE game.market_transactions ADD CONSTRAINT market_transactions_scope_check CHECK (market_scope IN (0, 1));
    END IF;
END $$;

-- dao/repairable_ship and dao/items/service_life: repairable-ship loss
-- recovery. Group and member identities share one sequence in the
-- 10,000,000,000,000-10,049,999,999,999 band, above player item and NPC
-- temporary IDs. Historical source item and member item references carry no
-- foreign key into game.items on purpose: the escrowed physical row is
-- deleted on withdrawal while the recovery record must survive it.
CREATE SEQUENCE IF NOT EXISTS game.repairable_recovery_groups_group_id_seq
    START WITH 10000000000000 MINVALUE 10000000000000 MAXVALUE 10049999999999 NO CYCLE;

-- One recovery event per lost source item. source_* columns freeze the fenced
-- original item row shape for reconcile proofs; position_* is the sampled
-- lethal position recorded as a loss fact, and loss_id carries the piloted
-- loss's canonical LossSettled identity (NULL for non-player sources).
CREATE TABLE IF NOT EXISTS game.repairable_recovery_groups (
    group_id               bigint PRIMARY KEY DEFAULT nextval('game.repairable_recovery_groups_group_id_seq'),
    beneficiary_id         bigint NOT NULL,
    source_kind            smallint NOT NULL CHECK (source_kind BETWEEN 0 AND 2),
    source_item_id         bigint NOT NULL,
    source_owner_id        bigint NOT NULL,
    source_type_id         integer NOT NULL,
    source_location_id     bigint NOT NULL,
    source_flag_id         integer NOT NULL,
    source_quantity        bigint NOT NULL CHECK (source_quantity > 0),
    source_singleton       boolean NOT NULL,
    source_x               double precision,
    source_y               double precision,
    source_z               double precision,
    source_brain_slot      integer,
    source_jump_clone_id   bigint,
    source_ship_assembly_id bigint CHECK (source_ship_assembly_id IS NULL OR source_ship_assembly_id > 0),
    source_system_id       bigint NOT NULL,
    occurred_at            bigint NOT NULL,
    position_x             double precision,
    position_y             double precision,
    position_z             double precision,
    loss_id                bigint,
    destination_station_id bigint NOT NULL,
    payment_expires_at     bigint NOT NULL CHECK (payment_expires_at > occurred_at)
);
CREATE UNIQUE INDEX IF NOT EXISTS repairable_recovery_groups_source_idx
    ON game.repairable_recovery_groups (source_item_id);
CREATE INDEX IF NOT EXISTS repairable_recovery_groups_beneficiary_idx
    ON game.repairable_recovery_groups (beneficiary_id);
-- dao/items/ship_assembly: the frozen original hull lifetime of a recovery
-- group; groups recorded before the cutover keep NULL rather than inventing
-- historical identity.
ALTER TABLE game.repairable_recovery_groups ADD COLUMN IF NOT EXISTS source_ship_assembly_id bigint
    CHECK (source_ship_assembly_id IS NULL OR source_ship_assembly_id > 0);

-- One escrowed recovery member. member_id and group_id come from the same
-- sequence. status: 0 awaiting_payment, 1 delivering, 2 ready,
-- 3 withdrawn, 4 abandoned, 5 expired; terminal statuses start at 3.
-- last_service_life is the remaining service life before the loss, not damage.
CREATE TABLE IF NOT EXISTS game.repairable_recovery_items (
    member_id              bigint PRIMARY KEY DEFAULT nextval('game.repairable_recovery_groups_group_id_seq'),
    group_id               bigint NOT NULL REFERENCES game.repairable_recovery_groups(group_id) ON DELETE CASCADE,
    item_id                bigint NOT NULL,
    original_owner_id      bigint NOT NULL,
    type_id                integer NOT NULL,
    flag_id                integer NOT NULL,
    quantity               bigint NOT NULL CHECK (quantity > 0),
    singleton              boolean NOT NULL,
    last_service_life      double precision NOT NULL
        CHECK (last_service_life >= 0.0 AND last_service_life <> 'Infinity'::float8 AND last_service_life <> 'NaN'::float8),
    repair_completed_at    bigint NOT NULL,
    paid_at                bigint,
    paid_amount            numeric(36,2) CHECK (paid_amount IS NULL OR paid_amount >= 0),
    delivery_completed_at  bigint,
    withdraw_expires_at    bigint,
    status                 smallint NOT NULL CHECK (status BETWEEN 0 AND 5),
    finished_at            bigint,
    withdrawn_item_id      bigint,
    -- Record invariants by status: unpaid rows carry no payment or deadline
    -- fields; active paid rows carry ordered deadlines; withdrawn keeps the
    -- new inventory mapping; abandoned stays unpaid; every terminal row is finished.
    CHECK (
        (status = 0 AND paid_at IS NULL AND paid_amount IS NULL
            AND delivery_completed_at IS NULL AND withdraw_expires_at IS NULL
            AND withdrawn_item_id IS NULL AND finished_at IS NULL)
        OR (status IN (1, 2) AND paid_at IS NOT NULL AND paid_amount IS NOT NULL
            AND delivery_completed_at IS NOT NULL AND withdraw_expires_at IS NOT NULL
            AND delivery_completed_at > repair_completed_at AND delivery_completed_at > paid_at
            AND withdraw_expires_at > delivery_completed_at
            AND withdrawn_item_id IS NULL AND finished_at IS NULL)
        OR (status = 3 AND paid_at IS NOT NULL AND paid_amount IS NOT NULL
            AND delivery_completed_at IS NOT NULL AND withdraw_expires_at IS NOT NULL
            AND finished_at IS NOT NULL AND withdrawn_item_id IS NOT NULL)
        OR (status = 4 AND paid_at IS NULL AND paid_amount IS NULL
            AND finished_at IS NOT NULL AND withdrawn_item_id IS NULL)
        OR (status = 5 AND finished_at IS NOT NULL AND withdrawn_item_id IS NULL)
    )
);
CREATE INDEX IF NOT EXISTS repairable_recovery_items_group_idx
    ON game.repairable_recovery_items (group_id);
CREATE UNIQUE INDEX IF NOT EXISTS repairable_recovery_items_active_item_idx
    ON game.repairable_recovery_items (item_id) WHERE status < 3;

-- dao/items/service_life: per-physical-item service-life damage; an absent
-- row means a pristine item.
CREATE TABLE IF NOT EXISTS game.item_service_life (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    damage  double precision NOT NULL
        CHECK (damage >= 0.0 AND damage <> 'Infinity'::float8 AND damage <> 'NaN'::float8)
);

-- dao/fighters: ship-carrier squadron roster, tube and irreversible member loss.
-- game.items remains the only owner, location and quantity authority.
CREATE TABLE IF NOT EXISTS game.fighter_squadrons (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    content_namespace text NOT NULL,
    content_version text NOT NULL,
    roster_generation bigint NOT NULL CHECK (roster_generation > 0),
    member_incarnation_high_water bigint NOT NULL CHECK (member_incarnation_high_water >= 0),
    controller_ship_id bigint REFERENCES game.items(item_id) ON DELETE SET NULL,
    controller_character_id bigint,
    control_epoch bigint NOT NULL CHECK (control_epoch >= 0),
    state text NOT NULL,
    revision bigint NOT NULL CHECK (revision >= 0),
    FOREIGN KEY (content_namespace, content_version) REFERENCES game.lua_content_versions (namespace, version)
);
CREATE INDEX IF NOT EXISTS fighter_squadrons_controller_ship_idx ON game.fighter_squadrons (controller_ship_id) WHERE controller_ship_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS game.fighter_members (
    squadron_id bigint NOT NULL REFERENCES game.fighter_squadrons(item_id) ON DELETE CASCADE,
    roster_generation bigint NOT NULL CHECK (roster_generation > 0),
    ordinal integer NOT NULL CHECK (ordinal >= 0 AND ordinal < 12),
    member_incarnation bigint NOT NULL CHECK (member_incarnation > 0),
    shield double precision NOT NULL CHECK (shield >= 0.0 AND shield <= 1.0 AND shield <> 'NaN'::float8),
    checkpoint_revision bigint NOT NULL CHECK (checkpoint_revision >= 0),
    PRIMARY KEY (squadron_id, roster_generation, ordinal)
);
CREATE UNIQUE INDEX IF NOT EXISTS fighter_members_incarnation_idx
    ON game.fighter_members (squadron_id, roster_generation, member_incarnation);
CREATE TABLE IF NOT EXISTS game.fighter_ability_states (
    squadron_id bigint NOT NULL REFERENCES game.fighter_squadrons(item_id) ON DELETE CASCADE,
    slot smallint NOT NULL CHECK (slot BETWEEN 0 AND 2),
    -- Resource values belong to individual members, not this slot fence.
    -- Slot-state generation; a write must match it together with revision.
    incarnation bigint NOT NULL CHECK (incarnation > 0),
    revision bigint NOT NULL CHECK (revision >= 0),
    PRIMARY KEY (squadron_id, slot)
);

-- Aggregate resources cannot reconstruct member-local history. Refuse legacy
-- attachments in this startup transaction before removing their old columns.
DO $$
DECLARE
    legacy boolean;
    squadron bigint;
    member bigint;
    ability bigint;
BEGIN
    SELECT NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema='game' AND table_name='fighter_squadrons' AND column_name='member_incarnation_high_water'
    ) OR EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema='game' AND table_name='fighter_ability_states'
          AND column_name IN ('remaining','cooldown_start','cooldown_end','rearm_checkpoint')
    ) INTO legacy;
    IF legacy THEN
        SELECT item_id INTO squadron FROM game.fighter_squadrons ORDER BY item_id LIMIT 1;
        SELECT squadron_id INTO member FROM game.fighter_members ORDER BY squadron_id LIMIT 1;
        SELECT squadron_id INTO ability FROM game.fighter_ability_states ORDER BY squadron_id LIMIT 1;
        IF squadron IS NOT NULL OR member IS NOT NULL OR ability IS NOT NULL THEN
            RAISE EXCEPTION 'fighter provenance conversion requires original member state: squadron %, member %, ability %', squadron, member, ability;
        END IF;
        ALTER TABLE game.fighter_squadrons ADD COLUMN IF NOT EXISTS member_incarnation_high_water bigint NOT NULL DEFAULT 0 CHECK (member_incarnation_high_water >= 0);
        ALTER TABLE game.fighter_squadrons ALTER COLUMN member_incarnation_high_water DROP DEFAULT;
        ALTER TABLE game.fighter_ability_states DROP COLUMN IF EXISTS remaining, DROP COLUMN IF EXISTS cooldown_start,
            DROP COLUMN IF EXISTS cooldown_end, DROP COLUMN IF EXISTS rearm_checkpoint;
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS game.fighter_member_ability_states (
    squadron_id bigint NOT NULL,
    roster_generation bigint NOT NULL CHECK (roster_generation > 0),
    member_incarnation bigint NOT NULL CHECK (member_incarnation > 0),
    slot smallint NOT NULL CHECK (slot BETWEEN 0 AND 2),
    remaining bigint CHECK (remaining IS NULL OR remaining >= 0),
    cooldown_start bigint,
    cooldown_end bigint,
    PRIMARY KEY (squadron_id, roster_generation, member_incarnation, slot),
    FOREIGN KEY (squadron_id, roster_generation, member_incarnation)
        REFERENCES game.fighter_members (squadron_id, roster_generation, member_incarnation) ON DELETE CASCADE,
    FOREIGN KEY (squadron_id, slot) REFERENCES game.fighter_ability_states (squadron_id, slot) ON DELETE CASCADE,
    CHECK ((cooldown_start IS NULL) = (cooldown_end IS NULL)),
    CHECK (cooldown_start IS NULL OR cooldown_end >= cooldown_start)
);
-- dao/items/fighters clears a destroyed squadron's binding before the item tree
-- deletes the squadron row, because this reference restricts deletion.
CREATE TABLE IF NOT EXISTS game.fighter_tubes (
    controller_ship_id bigint NOT NULL REFERENCES game.items(item_id) ON DELETE CASCADE,
    tube_flag integer NOT NULL,
    squadron_id bigint UNIQUE REFERENCES game.fighter_squadrons(item_id) ON DELETE RESTRICT,
    class text NOT NULL CHECK (class IN ('LIGHT', 'SUPPORT', 'HEAVY')),
    task text,
    phase text NOT NULL,
    generation bigint NOT NULL CHECK (generation > 0),
    started_at bigint,
    deadline bigint,
    revision bigint NOT NULL CHECK (revision >= 0),
    PRIMARY KEY (controller_ship_id, tube_flag),
    CHECK ((started_at IS NULL) = (deadline IS NULL)),
    CHECK (started_at IS NULL OR deadline >= started_at)
);
-- Settled member receipts outlive the item. They are not cascaded by item deletion.
CREATE TABLE IF NOT EXISTS game.fighter_member_losses (
    squadron_id bigint NOT NULL,
    roster_generation bigint NOT NULL,
    member_incarnation bigint NOT NULL,
    ordinal integer NOT NULL CHECK (ordinal >= 0 AND ordinal < 12),
    settled_at bigint NOT NULL,
    PRIMARY KEY (squadron_id, roster_generation, member_incarnation)
);


-- dao/schema_history: append-only record of which embedded schema each startup applied; history_id order is the latest row.
CREATE TABLE IF NOT EXISTS game.schema_application_history (
    history_id  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    applied_at  timestamptz NOT NULL DEFAULT clock_timestamp(),
    schema_hash text NOT NULL,
    build_commit text NOT NULL
);
CREATE INDEX IF NOT EXISTS schema_application_history_hash_idx
    ON game.schema_application_history (schema_hash);

-- dao/items/space_items: one lifecycle row per deployed mobile warp disruptor.
-- The physical root stays in game.items. ON DELETE RESTRICT keeps a live
-- lifecycle from disappearing with an unguarded item delete. deployment_id is
-- never reused; a later scoop of the same item gets a new one.
CREATE SEQUENCE IF NOT EXISTS game.space_item_deployment_id_seq;
CREATE TABLE IF NOT EXISTS game.space_item_state (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE RESTRICT,
    deployment_id bigint NOT NULL UNIQUE,
    kind text NOT NULL,
    phase text NOT NULL CHECK (phase IN ('unanchored', 'anchoring', 'anchored', 'unanchoring', 'deploying', 'active', 'reinforced')),
    deployed_at bigint NOT NULL,
    phase_started_at bigint NOT NULL,
    phase_ready_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    last_interaction_at bigint NOT NULL,
    revision bigint NOT NULL,
    terminal_epoch bigint NOT NULL DEFAULT 0,
    policy_namespace text NOT NULL,
    policy_version text NOT NULL,
    pending_terminal jsonb,
    field_radius_m double precision NOT NULL,
    anchor_delay_ms bigint NOT NULL,
    decay_seconds bigint NOT NULL,
    CHECK (
        revision >= 0 AND terminal_epoch >= 0 AND decay_seconds > 0
        AND ((kind = 'mobile_warp_disruptor' AND field_radius_m > 0 AND anchor_delay_ms > 0)
            OR (kind = 'ordinary_container' AND field_radius_m = 0 AND anchor_delay_ms > 0)
            OR (kind <> 'mobile_warp_disruptor' AND field_radius_m = 0 AND anchor_delay_ms = 0))
    )
);
-- Existing databases widen the same two constraints without rewriting rows.
ALTER TABLE game.space_item_state DROP CONSTRAINT IF EXISTS space_item_state_phase_check;
ALTER TABLE game.space_item_state ADD CONSTRAINT space_item_state_phase_check
    CHECK (phase IN ('unanchored', 'anchoring', 'anchored', 'unanchoring', 'deploying', 'active', 'reinforced'));
ALTER TABLE game.space_item_state DROP CONSTRAINT IF EXISTS space_item_state_check;
ALTER TABLE game.space_item_state ADD CONSTRAINT space_item_state_check
    CHECK (
        revision >= 0 AND terminal_epoch >= 0 AND decay_seconds > 0
        AND ((kind = 'mobile_warp_disruptor' AND field_radius_m > 0 AND anchor_delay_ms > 0)
            OR (kind = 'ordinary_container' AND field_radius_m = 0 AND anchor_delay_ms > 0)
            OR (kind <> 'mobile_warp_disruptor' AND field_radius_m = 0 AND anchor_delay_ms = 0))
    );

-- dao/items/secure_containers: salted credentials, never plaintext. A missing
-- row is unknown protection, not an implicit passwordless container.
CREATE TABLE IF NOT EXISTS game.secure_containers (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    general_hash bytea,
    configuration_hash bytea
);
CREATE TABLE IF NOT EXISTS game.secure_container_access (
    item_id bigint NOT NULL REFERENCES game.secure_containers(item_id) ON DELETE CASCADE,
    character_id bigint NOT NULL,
    session_id bigint NOT NULL,
    owner_id bigint NOT NULL,
    password_kind bigint NOT NULL CHECK (password_kind IN (1,2)),
    revision bigint NOT NULL,
    PRIMARY KEY(item_id,character_id,password_kind)
);

-- Secure audit-container configuration and native cursor audit history.
ALTER TABLE game.secure_containers ADD COLUMN IF NOT EXISTS config_flags integer NOT NULL DEFAULT 0
    CHECK (config_flags BETWEEN 0 AND 31);
CREATE TABLE IF NOT EXISTS game.alsc_logs (
    log_id bigint GENERATED BY DEFAULT AS IDENTITY (START WITH 2) PRIMARY KEY,
    container_id bigint NOT NULL REFERENCES game.items(item_id) ON DELETE CASCADE,
    log_date bigint NOT NULL,
    inventory_mgr_location_id bigint NOT NULL,
    location_id bigint NOT NULL,
    flag_id integer NOT NULL,
    actor_id bigint NOT NULL,
    action_id integer NOT NULL CHECK (action_id BETWEEN 1 AND 10),
    status integer NOT NULL CHECK (status IN (0, 1)),
    arg1 bigint NOT NULL,
    arg2 bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS alsc_logs_cursor_idx ON game.alsc_logs(container_id, log_date, log_id);
CREATE INDEX IF NOT EXISTS alsc_logs_id_idx ON game.alsc_logs(container_id, log_id);
-- Insert-only historical proof that a terminal committed. No foreign key:
-- the receipt must survive deletion of the item and its lifecycle row.
CREATE TABLE IF NOT EXISTS game.deployable_terminal_receipts (
    deployment_id bigint PRIMARY KEY,
    item_id bigint NOT NULL,
    operation_revision bigint NOT NULL,
    format_version integer NOT NULL,
    terminal_kind text NOT NULL CHECK (terminal_kind IN ('Scoop', 'Destroyed', 'Expired')),
    type_id bigint NOT NULL,
    source_owner_id bigint NOT NULL,
    source_location_id bigint NOT NULL,
    source_flag_id bigint NOT NULL,
    policy_namespace text NOT NULL,
    policy_version text NOT NULL,
    occurred_at bigint NOT NULL,
    actor_character_id bigint,
    destination_owner_id bigint,
    destination_location_id bigint,
    destination_flag_id bigint,
    expected_expires_at bigint,
    CHECK (
        (terminal_kind = 'Scoop' AND destination_owner_id IS NOT NULL AND destination_location_id IS NOT NULL AND destination_flag_id IS NOT NULL AND expected_expires_at IS NULL)
        OR (terminal_kind = 'Destroyed' AND destination_owner_id IS NULL AND destination_location_id IS NULL AND destination_flag_id IS NULL AND expected_expires_at IS NULL)
        OR (terminal_kind = 'Expired' AND destination_owner_id IS NULL AND destination_location_id IS NULL AND destination_flag_id IS NULL AND expected_expires_at IS NOT NULL)
    )
);
-- Frozen subtree/can evidence of the committed terminal, added for existing databases.
ALTER TABLE game.deployable_terminal_receipts ADD COLUMN IF NOT EXISTS cargo_evidence jsonb;

-- dao/items/persistent_debris: the lifecycle of one persistent ordinary loss
-- debris root (wreck, salvage residual container or capsule corpse). The physical root and
-- its contents stay in game.items; the row dies with its root through the
-- item cascade and carries no second rights copy. expires_at is the absolute
-- first-lethal FILETIME deadline a salvage replacement inherits unchanged.
CREATE TABLE IF NOT EXISTS game.persistent_debris (
    root_item_id   bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    source_ship_id bigint NOT NULL,
    killmail_id    bigint,
    kind           text NOT NULL CHECK (kind IN ('wreck', 'residual_can')),
    created_at     bigint NOT NULL,
    expires_at     bigint NOT NULL
);
-- Extend the original named check for existing databases as well as first starts.
ALTER TABLE game.persistent_debris DROP CONSTRAINT IF EXISTS persistent_debris_kind_check;
ALTER TABLE game.persistent_debris ADD CONSTRAINT persistent_debris_kind_check
    CHECK (kind IN ('wreck', 'residual_can', 'corpse'));
CREATE INDEX IF NOT EXISTS persistent_debris_expiry_idx ON game.persistent_debris (expires_at);
CREATE UNIQUE INDEX IF NOT EXISTS persistent_debris_source_idx ON game.persistent_debris (source_ship_id);

-- dao/killmails/loss: report typing plus the immutable physical-loss outcome
-- the loss transaction seals. report_kind 0 keeps the ordinary piloted
-- contract, report_kind 1 is the private unpiloted-asset report indexed by
-- the real owner in victim_id with victim_character_id left NULL.
ALTER TABLE game.killmails ADD COLUMN IF NOT EXISTS report_kind smallint NOT NULL DEFAULT 0;
ALTER TABLE game.killmails ADD COLUMN IF NOT EXISTS victim_character_id bigint;
ALTER TABLE game.killmails ADD COLUMN IF NOT EXISTS physical_loss jsonb;
-- One-time guarded backfill: only explicit pre-existing ordinary rows gain a
-- victim character on the new column; unpiloted-asset rows stay NULL.
UPDATE game.killmails SET victim_character_id = victim_id WHERE report_kind = 0 AND victim_character_id IS NULL;
CREATE INDEX IF NOT EXISTS killmails_report_owner_idx ON game.killmails (victim_id, kill_id) WHERE report_kind = 1;
-- One authority projection for admission, moderation and guarded ACL writes.
-- Personal voice/deadlines stay independent of organization grants.
CREATE OR REPLACE VIEW game.chat_channel_effective_members AS
WITH grants AS (
    SELECT channel_name, subject_id AS character_id, affiliation, 0 AS priority
    FROM game.chat_channel_members WHERE subject_kind = 'character'
    UNION ALL
    SELECT s.channel_name, ch.character_id, s.affiliation, 1 AS priority
    FROM game.chat_channel_members s
    JOIN game.characters ch ON s.subject_kind = 'corporation' AND s.subject_id = ch.corporation_id
    LEFT JOIN game.corporations co ON co.corporation_id = ch.corporation_id
    WHERE NOT ch.deleted AND (co.corporation_id IS NULL OR NOT co.deleted)
    UNION ALL
    SELECT s.channel_name, ch.character_id, s.affiliation, 2 AS priority
    FROM game.chat_channel_members s
    JOIN game.corporations co ON s.subject_kind = 'alliance' AND s.subject_id = co.alliance_id AND NOT co.deleted
    JOIN game.alliances al ON al.alliance_id = co.alliance_id AND NOT al.deleted
    JOIN game.characters ch ON ch.corporation_id = co.corporation_id AND NOT ch.deleted
), affiliations AS (
    SELECT DISTINCT ON (channel_name, character_id) channel_name, character_id, affiliation
    FROM grants
    -- A voice-only personal row does not shadow an organization affiliation.
    ORDER BY channel_name, character_id, (affiliation = 'none'), priority
)
SELECT a.channel_name, a.character_id, a.affiliation, COALESCE(m.invited, false) AS invited,
       COALESCE(m.voice, 'default') AS voice, m.voice_expires_at, m.ban_expires_at
FROM affiliations a
LEFT JOIN game.chat_channel_members m ON m.channel_name = a.channel_name
    AND m.subject_kind = 'character' AND m.subject_id = a.character_id;

-- Character-title ownership and equipment; services/character_titles.
CREATE TABLE IF NOT EXISTS game.character_titles (
    character_id bigint NOT NULL REFERENCES game.characters(character_id) ON DELETE CASCADE,
    title_id bytea NOT NULL CHECK (octet_length(title_id) = 16),
    granted_at bigint NOT NULL, -- FILETIME ticks, 100 ns since 1601.
    PRIMARY KEY (character_id, title_id)
);
CREATE TABLE IF NOT EXISTS game.character_equipped_titles (
    character_id bigint PRIMARY KEY,
    title_id bytea NOT NULL CHECK (octet_length(title_id) = 16),
    FOREIGN KEY (character_id, title_id)
        REFERENCES game.character_titles(character_id, title_id) ON DELETE CASCADE
);

-- Orbital skyhooks keep independent ownership when a sovereignty Hub changes.
CREATE TABLE IF NOT EXISTS game.skyhooks (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id) ON DELETE CASCADE,
    silo_id bigint UNIQUE REFERENCES game.items(item_id) ON DELETE SET NULL,
    system_id bigint NOT NULL,
    planet_id bigint NOT NULL UNIQUE,
    corporation_id bigint NOT NULL,
    alliance_id bigint,
    take_acl bigint REFERENCES game.access_groups(group_id) ON DELETE SET NULL,
    active boolean NOT NULL,
    state text NOT NULL,
    revision bigint NOT NULL CHECK (revision >= 0),
    content_version text NOT NULL,
    definitions_version text NOT NULL,
    settled_at bigint NOT NULL,
    deployed_at bigint NOT NULL,
    activation_at bigint,
    reinforced_until bigint,
    repair_at bigint,
    window_start bigint,
    window_end bigint,
    window_generation bigint NOT NULL DEFAULT 0,
    window_announced boolean NOT NULL DEFAULT false,
    window_open boolean NOT NULL DEFAULT false,
    link_character bigint,
    link_ship bigint,
    link_started bigint,
    link_complete bigint,
    link_alerts bigint NOT NULL DEFAULT 0 CHECK (link_alerts >= 0),
    shield double precision NOT NULL,
    armor double precision NOT NULL,
    hull double precision NOT NULL,
    silo_shield double precision NOT NULL,
    x double precision NOT NULL,
    y double precision NOT NULL,
    z double precision NOT NULL,
    CHECK ((window_start IS NULL AND window_end IS NULL) OR window_end > window_start),
    CHECK ((link_ship IS NULL AND link_character IS NULL AND link_started IS NULL AND link_complete IS NULL)
        OR (link_ship IS NOT NULL AND link_character IS NOT NULL AND link_complete >= link_started))
);
CREATE INDEX IF NOT EXISTS skyhooks_system_idx ON game.skyhooks(system_id,item_id);
CREATE INDEX IF NOT EXISTS skyhooks_corporation_idx ON game.skyhooks(corporation_id,item_id);
CREATE UNIQUE INDEX IF NOT EXISTS skyhooks_link_ship_idx ON game.skyhooks(link_ship) WHERE link_ship IS NOT NULL;
CREATE TABLE IF NOT EXISTS game.skyhook_reagents (
    item_id bigint NOT NULL REFERENCES game.skyhooks(item_id) ON DELETE CASCADE,
    type_id bigint NOT NULL,
    secure bigint NOT NULL CHECK (secure >= 0),
    surplus bigint NOT NULL CHECK (surplus >= 0),
    phase bigint NOT NULL CHECK (phase >= 0),
    split_phase bigint NOT NULL CHECK (split_phase >= 0 AND split_phase < 100),
    credit_num bigint NOT NULL DEFAULT 0 CHECK (credit_num >= 0),
    credit_den bigint NOT NULL DEFAULT 1 CHECK (credit_den > 0 AND credit_num < credit_den),
    secure_credit_num bigint NOT NULL DEFAULT 0 CHECK (secure_credit_num >= 0),
    secure_credit_den bigint NOT NULL DEFAULT 1 CHECK (secure_credit_den > 0),
    PRIMARY KEY(item_id,type_id)
);
CREATE TABLE IF NOT EXISTS game.skyhook_settings (
    item_id bigint PRIMARY KEY REFERENCES game.skyhooks(item_id) ON DELETE CASCADE,
    reinforce_hour bigint NOT NULL DEFAULT 0 CHECK (reinforce_hour >= 0 AND reinforce_hour < 24),
    tax_corporation double precision CHECK (tax_corporation BETWEEN 0 AND 1),
    tax_alliance double precision CHECK (tax_alliance BETWEEN 0 AND 1),
    tax_horrible double precision CHECK (tax_horrible BETWEEN 0 AND 1),
    tax_bad double precision CHECK (tax_bad BETWEEN 0 AND 1),
    tax_neutral double precision CHECK (tax_neutral BETWEEN 0 AND 1),
    tax_good double precision CHECK (tax_good BETWEEN 0 AND 1),
    tax_high double precision CHECK (tax_high BETWEEN 0 AND 1),
    standing double precision NOT NULL DEFAULT 0 CHECK (standing BETWEEN -10 AND 10),
    allow_alliance boolean NOT NULL DEFAULT false,
    allow_standings boolean NOT NULL DEFAULT false
);

-- Achievement state; all timestamps are FILETIME (100 ns since 1601).
-- The progress Registry owns source-event receipts, not this domain.
CREATE TABLE IF NOT EXISTS game.achievement_characters (
    character_id bigint PRIMARY KEY REFERENCES game.characters(character_id) ON DELETE CASCADE,
    total_score bigint NOT NULL DEFAULT 0 CHECK (total_score BETWEEN 0 AND 4294967295),
    cutoff bigint NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS game.achievement_states (
    character_id bigint NOT NULL REFERENCES game.achievement_characters(character_id) ON DELETE CASCADE,
    achievement_id bytea NOT NULL CHECK (octet_length(achievement_id)=16),
    value numeric(20,0) NOT NULL DEFAULT 0 CHECK (value BETWEEN 0 AND 18446744073709551615),
    completed_at bigint,
    cutoff bigint NOT NULL DEFAULT 0,
    qa_sequence numeric(20,0) NOT NULL DEFAULT 0 CHECK (qa_sequence BETWEEN 0 AND 18446744073709551615),
    binary_remainder jsonb NOT NULL DEFAULT '{"coefficient":"0","exponent":0}',
    isk_remainder smallint NOT NULL DEFAULT 0 CHECK (isk_remainder BETWEEN 0 AND 99),
    PRIMARY KEY(character_id,achievement_id)
);
CREATE TABLE IF NOT EXISTS game.achievement_members (
    character_id bigint NOT NULL,
    achievement_id bytea NOT NULL,
    value_type text NOT NULL,
    value text NOT NULL,
    artificial boolean NOT NULL DEFAULT false,
    PRIMARY KEY(character_id,achievement_id,value_type,value),
    FOREIGN KEY(character_id,achievement_id) REFERENCES game.achievement_states(character_id,achievement_id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS game.achievement_category_states (
    character_id bigint NOT NULL REFERENCES game.achievement_characters(character_id) ON DELETE CASCADE,
    category_id bytea NOT NULL CHECK (octet_length(category_id)=16),
    score bigint NOT NULL CHECK (score BETWEEN 0 AND 4294967295),
    PRIMARY KEY(character_id,category_id)
);
CREATE TABLE IF NOT EXISTS game.achievement_milestones (
    character_id bigint NOT NULL REFERENCES game.achievement_characters(character_id) ON DELETE CASCADE,
    source_kind smallint NOT NULL CHECK (source_kind IN (0,1)),
    source_id bytea NOT NULL CHECK (octet_length(source_id)=16),
    milestone_id bytea NOT NULL CHECK (octet_length(milestone_id)=16),
    reached_at bigint NOT NULL,
    points bigint NOT NULL CHECK (points BETWEEN 0 AND 4294967295),
    PRIMARY KEY(character_id,source_kind,source_id,milestone_id)
);
CREATE TABLE IF NOT EXISTS game.achievement_reward_entitlements (
    character_id bigint NOT NULL REFERENCES game.achievement_characters(character_id) ON DELETE CASCADE,
    source_kind smallint NOT NULL CHECK (source_kind IN (0,1)),
    source_id bytea NOT NULL CHECK (octet_length(source_id)=16),
    milestone_id bytea NOT NULL CHECK (octet_length(milestone_id)=16),
    reward_id bytea NOT NULL CHECK (octet_length(reward_id)=16),
    payload jsonb NOT NULL,
    earned_at bigint NOT NULL,
    definition_version text NOT NULL,
    PRIMARY KEY(character_id,source_kind,source_id,milestone_id,reward_id)
);
CREATE TABLE IF NOT EXISTS game.achievement_reward_claims (
    character_id bigint NOT NULL REFERENCES game.achievement_characters(character_id) ON DELETE CASCADE,
    source_kind smallint NOT NULL CHECK (source_kind IN (0,1)),
    source_id bytea NOT NULL CHECK (octet_length(source_id)=16),
    milestone_id bytea NOT NULL CHECK (octet_length(milestone_id)=16),
    reward_id bytea NOT NULL CHECK (octet_length(reward_id)=16),
    claimed_at bigint NOT NULL,
    delivery jsonb NOT NULL,
    PRIMARY KEY(character_id,source_kind,source_id,milestone_id,reward_id),
    FOREIGN KEY(character_id,source_kind,source_id,milestone_id,reward_id)
        REFERENCES game.achievement_reward_entitlements(character_id,source_kind,source_id,milestone_id,reward_id)
);

-- Whole-site success freezes the real participants in its completion transaction.
ALTER TABLE game.exploration_sites ADD COLUMN IF NOT EXISTS successful_participants bigint[] NOT NULL DEFAULT '{}';
ALTER TABLE game.exploration_sites ADD COLUMN IF NOT EXISTS completed_at bigint;
ALTER TABLE game.exploration_sites ADD COLUMN IF NOT EXISTS mandatory_containers bigint[];

-- Personal mercenary den economy; deliberately no skyhook FK: loss leaves an orphan.
CREATE TABLE IF NOT EXISTS game.mercenary_dens (
    item_id bigint PRIMARY KEY REFERENCES game.items(item_id),
    owner_id bigint NOT NULL, skyhook_id bigint NOT NULL,
    planet_id bigint NOT NULL, system_id bigint NOT NULL, type_id integer NOT NULL,
    enabled boolean NOT NULL, orphaned boolean NOT NULL DEFAULT false,
    reinforced boolean NOT NULL DEFAULT false,
    activation_at bigint NOT NULL, reinforced_until bigint,
    development bigint NOT NULL CHECK (development BETWEEN 0 AND 100),
    anarchy bigint NOT NULL CHECK (anarchy BETWEEN 0 AND 100),
    anarchy_workforce_percent bigint NOT NULL CHECK (anarchy_workforce_percent BETWEEN 0 AND 100),
    development_at bigint NOT NULL, anarchy_at bigint NOT NULL,
    development_remainder bigint NOT NULL CHECK (development_remainder >= 0),
    anarchy_remainder bigint NOT NULL CHECK (anarchy_remainder >= 0),
    evolution_paused_at bigint,
    production_at bigint NOT NULL,
    production_remainder bigint NOT NULL CHECK (production_remainder >= 0),
    production_paused_at bigint,
    production_seed bigint NOT NULL, production_ordinal bigint NOT NULL CHECK (production_ordinal >= 0),
    infomorphs bigint NOT NULL CHECK (infomorphs >= 0),
    content_version text NOT NULL, revision bigint NOT NULL
);
-- First-attack patrol lifecycle belongs to the den, not a reloadable NPC group.
ALTER TABLE game.mercenary_dens ADD COLUMN IF NOT EXISTS patrol_triggered boolean NOT NULL DEFAULT false;
CREATE UNIQUE INDEX IF NOT EXISTS mercenary_dens_skyhook ON game.mercenary_dens(skyhook_id) WHERE NOT orphaned;
CREATE INDEX IF NOT EXISTS mercenary_dens_owner ON game.mercenary_dens(owner_id,item_id);
CREATE INDEX IF NOT EXISTS mercenary_dens_system ON game.mercenary_dens(system_id,item_id);

-- Frozen personal tactical offers survive den loss for terminal audit.
CREATE TABLE IF NOT EXISTS game.mercenary_den_activity_clocks (
    den_id bigint PRIMARY KEY, next_at bigint NOT NULL, ordinal bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS game.mercenary_den_activities (
    id text PRIMARY KEY, den_id bigint NOT NULL, owner_id bigint NOT NULL,
    system_id bigint NOT NULL, template_id bigint NOT NULL,
    name_id bigint NOT NULL, description_id bigint NOT NULL,
    content_version text NOT NULL, reward_version text NOT NULL,
    development_impact bigint NOT NULL, anarchy_impact bigint NOT NULL,
    infomorph_bonus bigint NOT NULL, generated_at bigint NOT NULL,
    expires_at bigint NOT NULL, started_at bigint, completed_at bigint,
    status text NOT NULL CHECK (status IN ('offered','started','completed','expired','cancelled')),
    development_delta bigint NOT NULL DEFAULT 0,
    anarchy_delta bigint NOT NULL DEFAULT 0,
    generation_ordinal bigint NOT NULL,
    infomorph_delta bigint NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS mercenary_den_activities_owner ON game.mercenary_den_activities(owner_id,den_id);
CREATE INDEX IF NOT EXISTS mercenary_den_activities_live ON game.mercenary_den_activities(den_id,id) WHERE status IN ('offered','started');
CREATE UNIQUE INDEX IF NOT EXISTS mercenary_den_activities_generation ON game.mercenary_den_activities(den_id,generation_ordinal);

-- Activity dungeon runtime facts; static definitions stay in retained content packages.
CREATE TABLE IF NOT EXISTS game.dungeon_instances (
    activity_id text PRIMARY KEY,
    site_id bigint NOT NULL UNIQUE REFERENCES game.exploration_sites(site_id),
    owner_id bigint NOT NULL,
    system_id bigint NOT NULL,
    template_id bigint NOT NULL,
    content_version text NOT NULL,
    expires_at bigint NOT NULL,
    entered_at bigint,
    active_rooms bigint[] NOT NULL DEFAULT '{}',
    terminal text CHECK (terminal IN ('completed','expired')),
    terminal_at bigint,
    generation bigint NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS dungeon_instances_system_idx ON game.dungeon_instances(system_id);
CREATE TABLE IF NOT EXISTS game.dungeon_instance_waves (
    site_id bigint NOT NULL REFERENCES game.dungeon_instances(site_id),
    wave_key text NOT NULL,
    room_id bigint NOT NULL,
    started boolean NOT NULL DEFAULT false,
    cleared boolean NOT NULL DEFAULT false,
    PRIMARY KEY (site_id,wave_key)
);
CREATE TABLE IF NOT EXISTS game.dungeon_instance_members (
    npc_id bigint PRIMARY KEY,
    site_id bigint NOT NULL,
    wave_key text NOT NULL,
    type_id integer NOT NULL,
    x double precision NOT NULL,
    y double precision NOT NULL,
    z double precision NOT NULL,
    shield double precision NOT NULL DEFAULT 1,
    armor double precision NOT NULL DEFAULT 1,
    hull double precision NOT NULL DEFAULT 1,
    dead boolean NOT NULL DEFAULT false,
    FOREIGN KEY (site_id,wave_key) REFERENCES game.dungeon_instance_waves(site_id,wave_key)
);
CREATE INDEX IF NOT EXISTS dungeon_instance_members_site_idx ON game.dungeon_instance_members(site_id);

-- Ordinary Abyss runtime identities. Static content stays in retained packages.
CREATE TABLE IF NOT EXISTS game.abyssal_runs (
 run_id bigint PRIMARY KEY, generation bigint NOT NULL CHECK(generation > 0),
 revision bigint NOT NULL DEFAULT 0, owner_id bigint NOT NULL,
 mode_id bigint NOT NULL, tier bigint NOT NULL, weather bigint NOT NULL,
 content_version text NOT NULL, content_digest text NOT NULL,
 sampled_plan jsonb NOT NULL CHECK(jsonb_typeof(sampled_plan)='object'),
 origin_system_id bigint NOT NULL, origin_x double precision NOT NULL,
 origin_y double precision NOT NULL, origin_z double precision NOT NULL,
 created_at bigint NOT NULL, entrance_expires_at bigint NOT NULL,
 duration bigint NOT NULL CHECK(duration > 0), started_at bigint, deadline bigint,
 entrance_open boolean NOT NULL DEFAULT true,
 state text NOT NULL CHECK(state IN ('open','running','evacuating','completed','lost','evacuated','expired')),
 finished_at bigint,
 CHECK((started_at IS NULL) = (deadline IS NULL)),
 CHECK(deadline IS NULL OR deadline > started_at)
);
CREATE TABLE IF NOT EXISTS game.abyssal_members (
 run_id bigint NOT NULL REFERENCES game.abyssal_runs(run_id),
 character_id bigint NOT NULL, ship_id bigint NOT NULL, generation bigint NOT NULL,
 revision bigint NOT NULL DEFAULT 0, room bigint CHECK(room BETWEEN 1 AND 3),
 state text NOT NULL CHECK(state IN ('eligible','inside','returned','lost','evacuated','excluded')),
 entered_at bigint, finished_at bigint,
 PRIMARY KEY(run_id,character_id),
 CHECK((state='inside' AND room IS NOT NULL) OR state<>'inside')
);
CREATE UNIQUE INDEX IF NOT EXISTS abyssal_member_active_character ON game.abyssal_members(character_id) WHERE state IN ('eligible','inside');
CREATE UNIQUE INDEX IF NOT EXISTS abyssal_member_active_ship ON game.abyssal_members(ship_id) WHERE state IN ('eligible','inside');
CREATE TABLE IF NOT EXISTS game.abyssal_rooms (
 run_id bigint NOT NULL REFERENCES game.abyssal_runs(run_id),
 room bigint NOT NULL CHECK(room BETWEEN 1 AND 3), system_id bigint NOT NULL,
 generation bigint NOT NULL, revision bigint NOT NULL DEFAULT 0,
 activated boolean NOT NULL DEFAULT false,
 PRIMARY KEY(run_id,room), UNIQUE(run_id,system_id)
);
CREATE TABLE IF NOT EXISTS game.abyssal_leases (
 system_id bigint PRIMARY KEY, run_id bigint NOT NULL REFERENCES game.abyssal_runs(run_id),
 room bigint NOT NULL, generation bigint NOT NULL,
 UNIQUE(run_id,room), FOREIGN KEY(run_id,room) REFERENCES game.abyssal_rooms(run_id,room)
);
CREATE TABLE IF NOT EXISTS game.abyssal_objects (
 object_id bigint PRIMARY KEY, run_id bigint NOT NULL REFERENCES game.abyssal_runs(run_id),
 room bigint NOT NULL CHECK(room BETWEEN 0 AND 3), generation bigint NOT NULL,
 revision bigint NOT NULL DEFAULT 0,
 kind text NOT NULL CHECK(kind IN ('entrance','inner_gate','end_gate','required_npc','optional_npc','loot_target','scenery')),
 accepted_death_at bigint, loot_claimed_at bigint,
 CHECK((kind='entrance' AND room=0) OR (kind<>'entrance' AND room BETWEEN 1 AND 3)),
 CHECK(loot_claimed_at IS NULL OR (kind='loot_target' AND accepted_death_at IS NOT NULL))
);
CREATE INDEX IF NOT EXISTS abyssal_object_room ON game.abyssal_objects(run_id,room,generation);
CREATE INDEX IF NOT EXISTS abyssal_active_runs ON game.abyssal_runs(run_id) WHERE state IN ('open','running','evacuating');
