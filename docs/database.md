# Database

The database has four schemas:

- `sde` holds the typed, indexed static data tables.
- `sde_native` and `sde_compat` hold the raw static data bundles, one `jsonb` table per file.
- `game` holds everything players create: accounts, characters, items, the market, mail and so on.

The three static schemas are read once, at startup, into memory (`Sde`). The running server never queries them; while it runs it reads and writes `game` only.

`game.retail_prices` is written and read only during startup; after the captured-price upsert, the complete persisted table, including retained older entries, is loaded into the shared static dataset for all runtime price lookups.

Sovereignty development state and replay checkpoints are stored in
`game.sov_development` and `game.sov_development_checkpoints`. Journal indexes
support system and occurrence-ordered replay of the relevant durable events;
the original journal and receipts remain the source of facts.

`game.crate_rewards` records one receipt per reward item ID, with the opening character, crate type, destination location and flag, opening FILETIME and nullable first-confirmation FILETIME. Receipts are written in the same transaction as the reward items. They have no foreign key to items and survive a reward item's deletion or merge.

`game.crate_openings` stores durable opening replay receipts in the same transaction as source consumption and reward creation. Its primary key is `(character_id, session_id, call_id)`; it records `source_item_id`, `amount`, `stack_response` and nullable `selected_type_id`, plus parallel `reward_item_ids`, `reward_type_ids` and `reward_quantities` arrays in original return order. The three arrays have equal cardinality. IDs and amount are `bigint`, as are array elements; `stack_response` is boolean. There are no foreign keys to source or reward items, so their deletion does not remove the receipt. Matching requests return the saved result; the same key with different opening arguments is refused.

`game.crate_special_rewards` retains special entitlements after `OpenCrate` consumes the physical source. Its primary key is `(source_item_id, reward_kind, reward_id)`; `reward_kind` is `fitting` or `skill`. The receipt freezes the opening character, crate type, destination station and opening FILETIME. `available` and `claimed` are nonnegative bigint counts, with `claimed` initially zero; `claimed_at` is nullable until a claim succeeds. There is deliberately no foreign key to the consumed source item. Opening adds availability in the consumption transaction; a guarded claim spends availability and records the claimed count in the same ordinary durable transaction as the hull/equipment or skill grants. Receipts survive item deletion and restart.

`game.crate_special_claims` rejects reuse of a special claim's authenticated transport key `(character_id, session_id, call_id)`, even after another crate from the same stack is opened. It retains the source item, reward kind and ID, and claim FILETIME, all non-null; the source has no item foreign key. Inserting this receipt, spending the entitlement and granting assets or skills are one transaction. A failed claim rolls them all back; an old claim cannot spend a new entitlement or switch reward methods using its original key.

This additive `CREATE TABLE IF NOT EXISTS` supports fresh and existing schema application; first/repeat application and startup still require deployment verification. Stop older writers before deployment or downgrade, preserve the receipts and their granted assets/skills, and fix forward or restore a compatible backup rather than dropping receipt history. Older binaries cannot fulfill retained special claims. Automatic compression preferences add no table: they live only in the solar-system actor. Batch loot abandonment reuses existing persistent loot-rights rows; transient NPC loot remains memory-only.

Audit-log secure containers extend `game.secure_containers` with `config_flags` (integer, default 0, range 0-31) and add `game.alsc_logs` for durable audit entries. The log's container foreign key references `game.items` with cascading deletion, and its indexes support directional date/ID pagination. Log IDs start at 2 because the native viewer uses 1 as its initial exclusive cursor. Configuration and item mutations are recorded with their audit entries in the same transaction; incorrect password attempts retain a separate failure entry. Passwords use salted PBKDF2-HMAC-SHA256 hashes, never plaintext or reversible storage. First assembly or packaged deployment creates protection; a historical assembled box missing its protection record fails closed rather than being silently initialized.


`game.persistent_debris` tracks the current wreck or salvage-container root,
its original source, report and absolute expiry. Physical cargo stays in
`game.items` and sharing rights stay in `game.loot_rights`. The loss transaction
seals its immutable physical outcome in `game.killmails`; lifecycle deletion or
salvage does not erase that history. Existing servers that do not understand
these records cannot safely manage active debris.

The mobile-warp-disruptor terminal keeps one lifecycle row in `game.space_item_state` per deployed item. A prepare stores the immutable terminal fact and pending envelope, advances the lifecycle revision to the operation revision and the execution epoch, and creates one `game.jobs` recovery row whose payload is the immutable fact plus that prepared epoch; a later fence advances only the epoch. A proved destination refusal clears the exact pending envelope, advances the revision to operation+1 and the epoch by one, and writes no inventory, health, value or receipt change. A successful Scoop deletes the lifecycle row, inserts one `game.deployable_terminal_receipts` row and moves the item in the same default-durable transaction. A surviving lifecycle row at exactly operation+1 with no pending, together with the original immutable job whose prepared epoch is lower than the row epoch, is the positive abort witness; a NULL pending, a missing job or a larger epoch is never accepted alone as proof. After a later phase, a redeployment (new deployment id), an item move or a deletion that witness is gone and the outcome stays unknown rather than being reconstructed from current rows. Receipt and job bytes are never rewritten by recovery.

A manual Anchor/Lift acceptance settles the deployable's condition, position and lifecycle projection through the shared eligible writer in one `READ COMMITTED` transaction: the acknowledged (`saved`) revision is materialized to the actor's exact current projection and then advanced to operation+1 with the transitional phase, readiness and expiry. The same transaction registers one `deployable-lifecycle/<deployment>/<revision>` row in `game.jobs`. Drop and a manual extension that changes the deadline also register `deployable-lifecycle/expiry/<deployment>/<expires_at>`. Startup repairs a missing phase or expiry job once with `ensure_once`, leaving an existing lease and deadline unchanged. When the phase job is due and the deployment has not expired, it folds the resident actor's in-memory `current` projection to the stable phase and never writes the lifecycle row itself; the next joint checkpoint materializes it. A due expiry, live or cold, uses the same terminal as Scoop: one pending claim, one receipt and one guarded deletion of the root, with no cargo move. A first lethal hit uses that same terminal with kind Destroyed and does not settle ship insurance, a clone or a killmail. Scoop records the deployment owner as the source and the current ship's owner as the destination; execution rechecks both. A clean unclaimed deployment may unload with its system; a claim or a dirty projection still blocks.

The Mobile Homes depot uses the same lifecycle row with `kind` distinguishing it from `mobile_warp_disruptor` and kind-scoped column checks: a depot carries no field radius or anchor delay, and its phases are `deploying`, `active` and `reinforced`. A Drop registers the activation deadline `deployable-lifecycle/<deployment>/0` beside the expiry wakeup. Live folds ride the actor's own millisecond deadline timer; each `reinforced` materialization re-ensures the `deployable-lifecycle/<deployment>/<revision>` job inside the joint-checkpoint transaction as durable recovery only. The fold belongs to its countdown, not its revision, so a renewal that bumps the revision never cancels the deploying or reinforced fold. Renewal of `expires_at` rides the same dirty lifecycle projection and checkpoint as every other deployable change. A reinforcement exit folds through the shared deadline handler: the actor zeroes the shield at the original `phase_ready_at` and the condition revision dirties for the same joint write, while a late cold load re-anchors at that deadline so the shield recharges by real elapsed time. An ejected-cargo can shares the same lifecycle row under `kind` `mobile_depot_container` with the `active` phase and its own expiry wakeup; it owns a second durable deployment id, carries no field or depot behaviour and never spawns another can. The committed terminal's frozen subtree plan (each child line and the can identity) lives in `deployable_terminal_receipts.cargo_evidence` as forensic proof, while the receipt's scalar identity stays the commit proof.

Ordinary jetcans (`jettison_container`) and non-secure physical boxes (`ordinary_container`) share `game.space_item_state`, `game.deployable_terminal_receipts` and the existing lifecycle jobs. Item birth or packaged-unit placement, frozen loot rights, lifecycle and expiry job commit atomically. A jetcan batch never commits an empty newly created can. Whole-box collection guards the original deployment, revision, epoch and deadline, settles pending quantities and subtree custody, records its real Scoop receipt, deletes the lifecycle and rights and cancels its expiry job in the same transaction. It does not scatter contents. Expiry destroys the remaining subtree through the existing terminal owner. Position-version and actor membership checks prevent an old snapshot from reinstating a collected root. The jetcan-create cooldown is live-session state only; neither deadline is renewed by cargo interactions.


Repairable recovery uses `game.repairable_recovery_groups`, `game.repairable_recovery_items` and `game.item_service_life`. Physical inventory IDs and recovery group and member business IDs are distinct typed identities. Group and member IDs share `game.repairable_recovery_groups_group_id_seq`, bounded from 10000000000000 through 10049999999999 with `NO CYCLE`. A source item identifies at most one group; an active physical item belongs to at most one recovery member. Historical source and member item references deliberately have no foreign key to `game.items`; a withdrawn member records its replacement inventory ID. Service-life rows instead reference physical items with cascading deletion; an absent row means pristine.

Each member has immutable typed job identity and persisted payment, delivery and withdrawal deadlines managed by `game.jobs`. Due jobs resume after restart without resetting deadlines; RPC time checks and guarded transitions settle races. Fresh and existing databases can apply the schema repeatedly. Before rollback, stop old writers and the job runner and preserve recovery, item, life, wallet and job data; an older server cannot safely manage active custody or reconstruct consumed and recreated items. Do not destructively roll back the schema or discard history to downgrade.

Fighter ability resources are stored per live member and slot in
`game.fighter_member_ability_states`; `game.fighter_ability_states` contains
only slot incarnation/revision fences, and the squadron row retains a
nondecreasing member-incarnation high-water mark. Missing member resources
are unknown, not full, empty or unlimited. Startup refuses a legacy aggregate
layout with fighter attachments before removing old columns; its schema
transaction rolls back without deleting data. Stop old server and scheduler
writers before cutover. Once canonical resources have been written, use a
compatible backup and process boundary or fix forward; an aggregate-only
binary cannot safely reconstruct member history or rewind the high-water.
The ordinary split and merge guards do not prove that historical untracked
clones never existed, nor do they close all inventory operations that delete or
recreate fighter stacks. Treat an absent attachment as pristine only after a
trusted fresh cutover and closure of all such inventory operations.

Inventory quantity migration widens 15 scalar columns to `bigint`: `quantity`
in `items`, `market_transactions`, `contract_items`, `store_purchases`,
`redeem_tokens`, `module_charges` and `pending_reloads`, and `vol_entered`,
`vol_remaining`, `min_volume` and `plex_escrow` in each of `market_orders` and
`market_order_history`. It also widens `fittings.fit_qty` from `int4[]` to
`int8[]`, preserving existing array bounds and elements. The guarded migration
accepts the expected old or new type and refuses an unsupported shape.

Stop old server binaries before migration and back up the database. Reconnect
clients and pooled connections after the schema change so prepared statement
descriptors reflect the widened types. An older binary is not a safe downgrade
after migration; restore a compatible backup instead of narrowing live data.

`game.characters.newbie_bonus_claimed_at` is a nullable FILETIME: NULL leaves the character eligible for the one-time spare kit, and a successful grant writes it atomically with the six hangar items. The racial kit comes from the embedded server-authored rookie catalogue shared with provisioning; the independent replacement ship does not set this marker. Existing characters are not backfilled as claimed.

`game.characters.gm_npc_ignored` is a `boolean NOT NULL DEFAULT false` column installed by an idempotent `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`. A `true` value makes the character's piloted ship and the space drones it really owns ineligible NPC targets. The character DAO owns the only setter; positioned drone restore also reads it by joining the real owner's row, and unowned or missing owners read as false. The value belongs to the character row and follows ordinary character deletion; there is no revision or history column.

`game.characters.safety_level` is a `bigint NOT NULL DEFAULT 2` column installed by an idempotent `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`, with a `CHECK (safety_level BETWEEN 0 AND 2)` constraint. It persists the character's safety preference: `0` none, `1` partial, `2` full. New and existing characters default to full and no rows are backfilled. The ordinary bound `crimewatch.SetSafetyLevel` call and the GM `/cwatch safety` command share one guarded writer, and status reads go through the same DAO. Rolling the schema change back keeps the column and its stored values; older binaries simply ignore it.

`game.characters` stores `station_id`, `solar_system_id`, `constellation_id` and `region_id` as nullable columns. A character list may show a missing solar system. Selecting that character for the world still requires solar system, constellation and region: a missing coordinate returns a database decode error and is never replaced by zero or reported as an absent character.

`game.ship_dirt` stores one FILETIME per physical ship item, initialized once on the first authorized read or on the shared cold-prepare path for a physical hull, and atomically replaced by a reset through either the cleaning RPC or the GM `/dirt` command. Its item foreign key cascades on deletion; ownership changes do not reset it, and the timestamp belongs to the item, not its owner. It is independent of owner-bound bay settings.

`game.items.ship_assembly_id` identifies one assembled physical hull lifetime; it survives docking, boarding, ownership transfer and reload, but repackaging or loss ends it. `game.ship_kill_counts` follows that hull, and an eligible final blow increments it atomically with the victim's loss, without redirecting an old lifetime to a restored item. A recovery group retains the original source lifetime while escrow has no active lifetime; a withdrawn hull receives a new one with its retained history. The maximum bigint count is preserved without blocking loss.

Stop and drain all writers before the assembly cutover, record the known old baseline/schema hash, back up the entire pre-cutover database and ensure the SDE is populated. With `schema_on_start` and the schema guard enabled, a known superseded hash is refused before DDL; unseen older hashes or a disabled guard are not guaranteed to be refused. `schema_on_start=false` requires an already completed compatible cutover. A rollback build must retain the assembly writers and namespace decoder; otherwise stop writers and restore the entire pre-cutover database, including sequence, schema, history and retained content. The new column alone does not prevent an old binary from writing.

`game.ship_skin_licenses` stores dynamic licenses by the composite character and SKIN primary key; `expires_at` is a FILETIME, or NULL for permanent. `game.ship_skin_applications` is keyed by the actual ship item, with an item foreign key and a composite license foreign key, both cascading on deletion. Ownership changes and repackaging clear applications atomically but retain licenses. Ordinary SKIN definitions, license types, full compatible hull lists and regional flags come from static data loaded once at startup.

`game.lua_content_versions` stores only immutable published Lua package identities (namespace, version, schema version, compiler identity and SHA256); registration, source, data and frozen compiled snapshots live in deployment-owned `lua.content_pack_dir/<sha256>.json` files. `game.lua_content_activations` retains the unchanged append-only publication order. Startup authenticates every historical file against its identity in enabled and disabled modes and holds one shared catalogue; runtime consumers read neither these files nor these tables. Publication makes the file durable before its namespace-locked transaction stores the identity and activation, then installs the catalogue before swapping the generation. Back up and restore the database and complete retained archive together. Existing payload schemas require the explicit authenticated [export/cutover](setup.md#retained-lua-content-pack-upgrade); startup never silently deletes nonempty legacy payloads or falls back to them.

The existing `game.jobs` scheduler keeps the nearest finite SKIN expiry per character; grants, upgrades and removals reschedule it to the nearest finite expiry, and cancel it only when no finite licenses remain. No separate SKIN cache or notice log table is used. The schema can be applied on fresh or existing databases and repeatedly; rollback retains the stored data, but consumed license items are not automatically reissued.

`game.wallet_accounts` gives each owner and wallet key a stable account ID; it holds no balance. `game.market_transactions` stores the buyer's and seller's account IDs (NULL for an NPC side) and the matched order. `game.wallet_journal` records the supported core ISK producers, including transfers, taxed rewards, contracts, insurance, bounty payouts, dividends and organization charges as well as market and charged direct-skill movements. Amounts are `numeric(36,2)` and each balance snapshot is `numeric(37,2)`, committed in the same transaction as the money. A sale's gross row shows the balance before tax, which can exceed the wallet cap by at most one tax amount, hence the extra digit; character and corporation wallet balances stay `numeric(36,2)` and remain authoritative. Applying the schema fills in account IDs for earlier personal fills without inventing historical journal rows. Account/date/journal-ID ordering supports the current wallet's bounded period reads.

`game.contracts` monetary columns (`price`, `reward`, `collateral`, `paid_deposit`, `auction_tax_maximum`) and `game.contract_bids.amount` migrate idempotently from floating point to `numeric(36,2)`. The migration rounds existing values to cents without inventing lost historical precision; volume remains floating point. `auction_tax_rate_millionths` stores the creation-time rational tax rate as an integer numeric value, so delayed settlement does not recompute policy from changed skills. Runtime settlement and fee arithmetic use integer cents, not floats read back from the wire. Fresh and existing databases apply the same additive migration path; schema repeat and rollback compatibility must be verified before deployment. An old floating-point settlement binary must not resume against active exact-cent contracts: stop writers and the job runner and preserve the contract, bid, wallet and journal records before an authorized downgrade.

`game.npc_bounty_pools` holds one character's open NPC bounty batch, keyed by `(character_id, system_id)` so each source system keeps its own absolute amount, total kill count, immutable legacy kill count and new-generation security gain. `legacy_kill_count` is the unpaid count at the one-time generation cutover and is never increased by a later kill. `security_gain_log` is the finite nonnegative log of accepted new gains; NULL means an exact full gain, not an unknown or legacy row. Checkpoints overwrite the complete values absolutely in one statement and arm the batch's `game.jobs` payout row in the same durable transaction. The payout prices the legacy count with its own process rate, combines that with the stored new gain, and writes one security update. There is no historical skill backfill. The payout also writes one wallet journal row per source system (entry type `refBountyPrizes`, and `refCorporationTaxNpcBounties` for the corporation share), including zero-net rows. The migration applies on fresh or existing databases and repeatedly; a repeated start does not reclassify kills accepted after the cutover. A count-only downgrade is not lossless while unpaid new gains remain.

`game.market_orders` and `game.market_order_history` retain the issuer in `char_id`, nullable `corporation_id`, `wallet_key`, and nullable `source_location_id` and `source_flag_id`. Personal and NPC rows use NULL corporation, cash key and no source; corporate rows require an issuer and a valid division key, with both source fields for sells and neither for buys. Ownership checks enforce these shapes. Partial corporation/order and corporation/wallet/order indexes support active queries, and corporation/closed/order indexes support history. Accepted immediate buys receive unique order-sequence IDs and terminal history rows, including their actual remainder.

Transaction buyer and seller IDs identify actors, while their account IDs join `game.wallet_accounts` to the real financial owner and key. Corporate transaction reads project each authorized account side independently, so a cross-division fill can yield two rows without duplicating the stored fill or public volume. Legacy rows retain NULL corporation and the cash default; existing personal account backfill does not infer corporate intent, historical fees, cash movements or journals. Schema additions are designed for repeated application to existing databases; an older personal-only settlement binary must not be deployed while corporate orders exist. Preserve the ledger and settle with owner-aware code instead of clearing orders or destructively rolling back.

## Contact labels, corporation access groups and dividends

`game.org_labels` is the shared contact-label definition store for character,
corporation and alliance owner IDs. Personal masks remain in
`game.char_contacts.label_mask`; organization masks remain in
`game.org_contacts.label_mask`. Existing columns and owner namespaces are reused,
without copying contacts or introducing a second label table. Deleting a personal
label clears its bit only from that character's contacts in the same transaction.

`game.access_groups` retains stable group IDs and existing ACL references. The
partial unique index `access_groups_corporation_creator_idx` permits one default
group per player-corporation creator ID (98000000 through 98999999), leaving
character-created groups unchanged. The DAO lazily ensures the current live
corporation's default group; schema replay does not create a snapshot of members.
Current characters and effective corporation roles are the authority for this
group, not `game.access_group_members`. Group reads, bookmark roles and Skyhook
ACL checks share that live authorization, as do the Hub workforce/fuel policies
used by Mercenary Dens; Den storage and extraction remain owner-only.

`game.corp_dividends.pay_shareholders` is added with
`ADD COLUMN IF NOT EXISTS`, `NOT NULL DEFAULT true`: existing receipts keep their
original shareholder meaning, while member payouts explicitly write false.
`game.corp_dividend_recipients.shares` remains the positive allocation weight,
with one for each recipient in member mode. Recipient amounts and the distributed
total remain `numeric(36,2)`; `requested` retains the original `double precision`
RPC amount. Member allocation uses exact integer cents and
independent floor division; the receipt's distributed amount is the actual total
debited, not the requested total including retained remainder. Receipts, both
sides of the wallet journal and stored dividend notifications are written in the
same ordinary durable business transaction as balances.

Fresh and existing databases use the same additive statements, and repeated
application leaves definitions, masks, group IDs and old receipts unchanged.
Conflicting historical corporation-created groups make the unique-index creation
fail: the enclosing schema transaction rolls back rather than selecting one
group, deleting rows or rewriting consumers' references. Preserve the conflicting
rows and references for operator-approved reconciliation before retrying.
Before a downgrade, stop writers and preserve all labels, masks, groups,
references, receipts, notifications and journal data. Do not drop the new column
or index to downgrade. An older binary cannot interpret member receipts or
enforce live corporation-group authority; retain compatible readers/writers or
restore a compatible backup rather than running it against this state. These
first/repeat/rollback properties require deployment verification; this guide is
not an execution result.

## Chat passwords, fleet presets and mailing-list fees

`game.chat_channels.password_hash` is added with `ADD COLUMN IF NOT EXISTS`
as nullable `bytea`. NULL means no room password. The encoded value contains a
version byte, a 16-byte random salt and a 32-byte PBKDF2-HMAC-SHA256 digest using
600,000 iterations; plaintext passwords are never persisted or logged.
Organization affiliation rules reuse `game.chat_channel_members` subject kinds
and the effective-members view rather than copying corporation/alliance rosters.

`game.character_settings` stores owner-scoped settings under
`(character_id, setting_key)`, with cascading character deletion. The `bytea`
value retains original Python 2 string bytes; `is_unicode` distinguishes UTF-8
Unicode values. Byte strings are limited to 102,400 bytes; Unicode settings are
limited to 102,400 UTF-16 code units at the RPC boundary and 409,600 UTF-8 bytes in storage.
Fleet preset YAML uses this
same store, not a second fleet persistence mechanism; live fleets remain transient.

`game.mailing_lists.cost` is added with `ADD COLUMN IF NOT EXISTS` as
`numeric(36,2) NOT NULL DEFAULT 0 CHECK (cost >= 0)`. Existing lists remain free.
Charged submissions debit the sender, credit the list owner's personal wallet,
write both wallet-journal sides and deliver the message in one ordinary durable
transaction. Owners and operators pay no fee; refusal rolls back the whole send.
No transfer RPC or ownership migration is introduced.

Apply these additive statements on fresh and existing databases and verify
repeat application before deployment. Stop old writers before upgrading.
Preserve password hashes, organization rules, fees, mail and wallet history on
rollback: an older binary cannot enforce the new admission or charging rules.
Use compatible writers or restore a compatible backup rather than dropping
columns or silently running the old behavior against this state.

`game.progress_events` journals durable game events in the transaction that produces them, one row per event, keyed by its source: the natural row ID where the event has one, otherwise the transaction invocation and ordinal. `game.progress_subscriptions` and `game.progress_subscription_kinds` record the registered consumers, and `game.progress_deliveries` holds one receipt per consumer and event, acknowledged in the same transaction that applies it. Rows are not deleted automatically. See [progress events](progress-events.md).

`game.progress_subscriptions` is a startup projection: reconciliation writes the declared consumers and kinds, then reads back the enabled flags once, and receipt creation and polling afterwards use only that snapshot. A manually changed `enabled` flag takes effect at the next startup; consumers disabled during an interval keep their pending receipts but are not polled, and re-enabling does not create receipts for events journaled while disabled. `game.progress_deliveries` also records a capped `permanent_rejections` budget and a `terminal_at` FILETIME: a receipt whose consumer explicitly reports a permanent refusal more than `progress.permanent_retry_limit` times turns `terminal`, is never polled and is never acknowledged as applied. Terminal rows are retained; nothing deletes, applies or reschedules them automatically. Inspect them with:

```sql
SELECT d.consumer_key,d.event_id,d.attempts,d.permanent_rejections,
       d.terminal_at,d.last_error,e.kind,e.source_namespace,e.source_key,
       e.subject_character_id
FROM game.progress_deliveries d
JOIN game.progress_events e ON e.event_id=d.event_id
WHERE d.state='terminal'
ORDER BY d.terminal_at,d.consumer_key,d.event_id LIMIT 100;
```

To restore one, stop the server and scheduler, keep the diagnostic rows, fix the consumer or the data it rejects, then reschedule the exact receipt by primary key:

```sql
BEGIN;
UPDATE game.progress_deliveries
SET state='pending',permanent_rejections=0,terminal_at=NULL,next_attempt_at=0
WHERE consumer_key=:'consumer_key' AND event_id=:'event_id'::uuid
  AND state='terminal'
RETURNING consumer_key,event_id,state,attempts,permanent_rejections,last_error;
COMMIT;
```

The update must return exactly the selected row; zero rows means it is not terminal. `attempts` and `last_error` are preserved, the event row is never edited and a receipt is never set to `applied` by hand. Restarting with a lower limit does not reschedule or terminate rows by itself; the next permanent rejection applies the new limit. A build that predates the `terminal` state cannot read or write these receipts, so do not roll back to one while terminal rows exist.

`game.skill_plans` stores ordered personal and corporation plan steps. Exactly one owner is set: `character_id` for a personal plan, or `corporation_id` plus a 16-byte `category_id` for a corporation plan. Sixteen zero category bytes mean no category. `game.skill_plan_milestones` stores their targets and cascades on plan deletion; `game.skill_plan_milestone_progress` stores derived viewer snapshots, not authoritative trained skills. `game.skill_plan_tracking` stores one personal or certified target per character, with no row for cancellation. Startup migrates the legacy active column without selecting among conflicting active plans; conflicts and structurally invalid rows stop migration with their identifiers. After SDE loading, obsolete or otherwise invalid legacy definitions are logged without rewriting them. Skill changes are journalled and consumed through the progress delivery mechanism; startup, login and milestone reads recover snapshots. The owner and category columns are additive and idempotent. A build that predates them cannot read corporation rows, so prefer a corrected build that preserves the data over a downgrade. A full rollback means a maintenance-window restore of a matching database snapshot and binary; the operator decides, knowing that writes since the snapshot are lost.

Personal plan names and descriptions are limited to 50 and 1000 UTF-16 code units respectively, matching the client's narrow Python Unicode ABI. Startup checks existing text using the same units and reports the plan and character on conflict; it never truncates stored text.

Milestone event reconciliation takes a character lock, reads initial definitions, locks their sorted parents, rereads definitions, then reads skills and queue and performs one batch upsert when targets exist. Durable delivery locking and acknowledgement are separate platform work. A specific-plan read or creation uses the same reconciliation after the existing training timeline has advanced and released its market lock; it does not query once per milestone or load fit solely for reconciliation.

Native prerequisite cycles do not prevent startup. A stored milestone whose target reaches a cycle is audited and reconciled to an invalid, incomplete snapshot with zero SP; `valid` is a derived database field, not a client wire field. Delivery is acknowledged normally.

`game.corporations_corporation_id_seq` is capped at `MAXVALUE 98999999 NO CYCLE`, matching the client's closed `maxPlayerCorporation` range; creating a corporation beyond it is refused to the caller. Before deploying this schema to an existing database, stop old writers, back up the database, and check the sequence and row high-water marks:

```sql
SELECT s.last_value, s.is_called, q.seqmax, q.seqcycle,
       (SELECT max(corporation_id) FROM game.corporations) AS max_corporation_id
FROM game.corporations_corporation_id_seq AS s
JOIN pg_sequence AS q
  ON q.seqrelid = 'game.corporations_corporation_id_seq'::regclass;
```

A sequence `last_value` or corporation row ID above 98999999 blocks the upgrade, including IDs of deleted rows: the schema transaction fails and rolls back without changing the sequence or rows. Preserve the original values, the offending rows and the error, and hand the historical data to operator-approved remediation; do not delete rows, renumber IDs, dial the sequence back or raise the production cap automatically. A sequence at 98999999 with `is_called` true is exhausted but valid: startup succeeds and only further creation is refused. Deployments that run with `schema_on_start=false` must apply the schema explicitly inside a single transaction and stop on any error; running the ALTER and setval statements separately under autocommit is not equivalent to the startup transaction. Downgrading does not mean lifting the cap to keep issuing out-of-range IDs: restore a compatible backup or keep the service down until the approved fix lands.

Lifecycle:

- **First start.** `scripts/db-init.sh` loads `db/<schema>/<table>.sql.gz` into an empty volume. Tables whose foreign keys aren't satisfied yet are retried until everything is loaded.
- **Every server start.** The server applies `crates/space-sim/sql/game_schema.sql`, loads the captured retail prices, and seeds the NPC market if it is empty. Schema replay never moves an ID sequence backwards. A start that applies the schema also records its hash and build commit in `game.schema_application_history` (see Schema history below). It then reads the static data it uses from `sde`, `sde_native` and `sde_compat` into memory once; after startup the server never queries those schemas, so static data changes take effect at the next start. Scheduled jobs are kept in `game.jobs`: jobs that fell due while the server was down run right after the start, and a job left half-done by a crash runs again once its lease expires, so every job must be safe to repeat.
- **Reset.** Remove the database volume to start over (`docker compose down`, then `docker volume rm infinity_pgdata`). The next `docker compose up` imports the dumps again.
- **Rebuild the static data.** Put the static data JSONL bundles (`eve-online-client-static-data-<build>-jsonl` and `eve-online-static-data-<build>-jsonl`) under `./sde/`, run `docker compose run --rm sde-import`, then restart the server.
- **Refresh the dumps.** `scripts/db-dump.ps1` replaces the folders under `db/` with dumps of the running database.

Schema history:

Every start that applies `game_schema.sql` records one row in `game.schema_application_history`: the SHA-256 of the embedded schema text and the build commit. Rows are append-only and ordered by identity, so the newest row is the latest application regardless of timestamps. Replaying the same schema from the same build adds no duplicate: the pair of schema hash and build commit suppresses a second row rather than recording every successful startup.

With `database.schema_downgrade_guard` at its default `true`, a start whose embedded schema hash was already recorded but is no longer the newest refuses before the schema batch runs, and the error names the build commit that applied the newest recorded schema. Setting it `false` is an explicit compatibility opt-out: the refusal is skipped but every successful application is still recorded. `database.schema_on_start = false` bypasses both, computing no hash and touching no history.

The guard's limits are fixed. A binary built before the guard existed cannot enforce it, since only builds carrying the check read history at all. A first start on a fresh or never-recorded database is always accepted, because nothing is recorded to compare against, and an unrelated divergent branch whose schema hash was never recorded cannot be recognized as a downgrade either. Recovery means stopping the old writer and checking a compatible backup; never erase history rows and never narrow the schema to pretend an older one is current.

Every pooled connection keeps a prepared-statement cache: `Db` statements and
the managed transaction facade prepare each distinct SQL text once per
connection and reuse it, so a repeated statement costs one round trip fewer
than its first execution; cold and uncached executions are unchanged. The
startup schema batch and the startup schema migrations bypass the cache, as do
the contract owner query (its row LIMIT is interpolated into the SQL text),
corporation member searches (per-clause generated SQL) and regional best-ask
reads (the generic plan misestimates their input rows). Verified connection
recycling and the no-statement-retry policy are unchanged.

## Business transactions

New business operations use `db.transaction` for atomic rollback and its
deadlock/serialization retry, with conditional SQL and uniqueness constraints
guarding state changes. See the [database rules](../AGENT.md#database).
`CommitResultLost` test-injection controls are limited to existing isolated
fixtures and do not establish PostgreSQL wire-acknowledgment loss. The existing
production terminal receipts, forensic proof and abort witnesses documented
above are mechanism-specific historical exceptions, not templates for new
business operations.

## Commit durability

Ordinary transactions retain PostgreSQL's configured commit policy. The server can opt in individual loss-tolerant transactions by issuing `SET LOCAL synchronous_commit = off` immediately after BEGIN. It does not change global or session settings, and the setting ends with that transaction, including rollback.

The approved writes are periodic ship and drone position and condition snapshots, their frozen combat facts, and the separate NPC map-event projection. A combat snapshot inserts its source journal and initial pending deliveries together; consumers still claim and apply receipts in ordinary synchronous transactions. Ownership, money, skills, scheduler control, receipt updates, NPC death settlement and actor-boundary writes are not asynchronous. Sovereignty capture checkpoints remain synchronous because their lock helper can initialize an ownership row.

Acknowledgement of an asynchronous commit is not confirmation that WAL reached durable storage. A PostgreSQL crash, an operating-system crash, power loss or an immediate PostgreSQL shutdown can lose recent whole asynchronous transactions. The normal WAL-writer risk window is up to three times `wal_writer_delay`, about 600 ms with the default 200 ms setting. The actor's existing snapshot interval is a separate window; periodic failures and skipped saves are not bounded by the WAL-writer delay. A later synchronous write commit flushes the earlier WAL it depends on, preserving a consistent recovery prefix.

A game-server exit does not stop PostgreSQL. PostgreSQL continues flushing WAL, and a clean PostgreSQL shutdown flushes pending WAL. Final snapshot writes use the ordinary commit policy, but an empty final flush is still a no-op: it does not make earlier asynchronous commits durable. There is no extra shutdown WAL barrier or forced rewrite of clean state.

Set `database.loss_tolerant_async_commit = false`, or `DATABASE_LOSS_TOLERANT_ASYNC_COMMIT=false`, and restart to disable every opt-in. This requires no schema rollback and does not change any PostgreSQL setting or retroactively confirm earlier asynchronous commits. Keep the ordinary PostgreSQL commit policy and `fsync` enabled for durable business operations. See [PostgreSQL asynchronous commit](https://www.postgresql.org/docs/current/wal-async-commit.html) for the durability model.

## Integrity checks

`crates/space-sim/sql/integrity_checks.sql` is a standalone operator audit; the server never loads or runs it. Run it by hand against an initialized database:

```sh
PGOPTIONS='-c default_transaction_read_only=on -c statement_timeout=5000' psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1 -f crates/space-sim/sql/integrity_checks.sql
```

Each of the ten independent SELECTs reports one invariant: item locations in the player band missing a real item or durable trade parent, item location cycles through real items, item owners absent from every player and static identity set, item quantities outside the singleton and plastic-wrap shapes, `module_charges`, `weapon_banks` and `insurance` rows whose ship item is gone, entity scheduler jobs whose closed-set name target no longer exists, live characters with a missing or foreign-owned selected ship, and live characters with no solar system.

Every statement returns `check_name`, `primary_key`, `explanation`. A non-empty check emits one summary row first (`primary_key` NULL, `explanation` = `total_count=N`, the count before sampling) then at most 100 detail rows sorted by key. A clean check returns zero rows; a timeout, missing table or permission error is a failure, not a clean result. Statements run in autocommit snapshots, so the report is not one consistent point in time and may run online.

Boundaries are deliberately narrow. The parent check covers only client item-band locations (>= 100000000) and treats real trade IDs, the complete recovery business-ID band (10000000000000 through 10049999999999) and brain-in-body locations (`location_id` = `owner_id`, flags 88/89) as legal non-item parents without verifying the referenced entity exists; below-band locations such as static stations and negative contract escrow are not audited. The quantity check accepts singleton -1 (original) and -2 (copy) and plastic-wrap negative volumes without blueprint-type or research validation, and reports negative non-singleton stacks while making no health claim about a zero stack. Owner existence includes retained soft-deleted and static identities, so no `deleted` filter applies there; only the two character checks exclude deleted characters, and a NULL `ship_id` before first selection is legal. The entity-job check audits only the kind + name shapes enumerated in the SQL file; unknown or malformed job names are not validated, and jobs whose targets may legally be deleted before the runner acknowledges them (kill-right, sovereignty, war-invite and chat-restriction expiries, plus periodic maintenance jobs) are out of scope. There is no wallet check: legal balance writes such as insurance premium and payout go through plain debit and credit paths that record no journal row, and gross or escrow journal snapshots are intermediate values, so comparing the balance to the newest journal row cannot be made reliable.

Results are for investigation only: they never repair data, delete rows or dial sequences back. Rolling back the checks means removing the file and its test; it never touches business data.
