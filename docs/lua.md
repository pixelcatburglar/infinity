# Lua extensions

The server loads top-level `.lua` files from `lua.scripts_dir` at startup. The
default is `crates/space-sim/lua`, relative to the server working directory.
`[lua].mod_dirs` defaults to `[]` and adds independent script roots; entries
must not be empty. The primary root is loaded first, followed by the configured
roots, with top-level files sorted within each root. Each root uses the same
loading rules: subdirectories can contain text modules for `require`, but are
not loaded as scripts. `require` is confined to the canonical root of the
calling script and cannot resolve modules from another root.

`data.load("catalog.items")` reads `catalog/items.json` under the calling
script's canonical root. Names consist of nonempty dot-separated segments of
ASCII letters, digits and underscores. It cannot read another root or follow
symlinks outside its own root. JSON files and subdirectories are not discovered
as scripts.

JSON objects become string-keyed Lua tables and arrays become 1-based tables.
Signed integers become Lua integers; other numbers become floats. Strings and
booleans retain their values. JSON null and nesting deeper than 64 are rejected.
The file is bounded before parsing by `lua.data_file_limit_bytes` (default
4194304 bytes, 4 MiB), separately from the normal Lua VM memory limit, which
also counts allocations for the decoded Lua result. Failures are runtime errors
naming the data; JSON parse errors include the serde line and column.

There is no host data cache: every `data.load` call reads the file afresh.
If a module calls it at top level, `require` caches the module's result; reload
recreates the modules and reads the data again.

`content.data("shipadaptionnodes")` instead reads an operator-published content
bundle captured once when the VM generation is built. It is not `data.load`:
the latter remains for server-authored files. Registration, datasets, policy
and messages are pinned together for that generation. Typed handles preserve
this identity; scripts cannot choose another character or forge a plan.
Change the authored content version when policy, messages or registration
changes: retained versions are immutable and reject different bytes under the
same version and hash. See [setup](setup.md) for publication.

The fields-deployables package version `3-space-cargo` adds typed ordinary
container rules in its existing lifecycle policy: jetcan lifetime and successful
creation cooldown in seconds, and the UTC hour of a physical box's strictly
future expiry boundary. Exact FILETIME arithmetic implements the boundary;
there is no downtime scheduler or interaction renewal. New producers require
these fields. Retained probe-only and depot packages remain rebuildable without
ordinary-container rules; deploying the new source requires publishing a new
immutable package rather than replacing the old version's bytes.

The same namespace's `4-automatic-tractors` package retains the probe, depot
and ordinary-container rules and adds the nine automatic-tractor target-family
routes. `tractor_rules` explicitly forbids renewal and automatic salvage,
requires whole-subtree destruction at expiry, and ejects remaining cargo on
scoop. The engine validates these closed terminal choices and performs the
existing lifecycle, motion and inventory transactions. Activation, decay,
range, towing velocity, capacity and cargo drop percentages remain typed SDE
data loaded at startup, never Lua polling or copied numeric content. Retained
older packages rebuild without gaining new tractor behavior; every existing
deployment continues to use its stored namespace/version. Publish the new
immutable content version before deploying a tractor; do not overwrite old
package bytes or re-import the static dataset.

Exploration requires a separate `exploration_dungeons` mod in `lua.mod_dirs`.
It does not replace the runtime SDE or the ship-adaption bundle. Produce the
deployment input from a record archive, authored packs and matching runtime
COPY exports, without executing the source application or connecting to SQL:

```sh
python3 scripts/convert-dungeon-content.py \
  --records <records.zip> --packs <author-packs> \
  --runtime-exports <runtime-exports> --existing-ids <existing-ids.json> \
  --output <projection>
python3 scripts/convert-dungeon-content/production.py \
  --projection <projection> --records <records.zip> \
  --runtime-exports <runtime-exports> \
  --policy-source crates/space-sim/lua/content/exploration_dungeons \
  --npc-pools <npc-pools.json> --npc-profiles <npc-profiles.json> \
  --output <mod-root>
```

Both output directories must be new. The projection exits with status 2 when
it finds compatibility gaps; inspect its reports before publication. The
production converter explicitly assigns reported gaps to the checked-in
existing-server author policy, never to a runtime fallback. Review that choice
for new source inputs. `publication.json` records coverage, input digests and
the generated version. Keep source records and converted data outside Git.
Add `<mod-root>` to `lua.mod_dirs` while preserving other roots and the
authenticated `lua.content_pack_dir` archive. A missing exploration package
fails enabled Lua startup rather than silently restoring the old generator.

The JSON layout compiles into immutable Rust definitions; only the small
closed `Compile` input enters Lua. It uses the existing retained-content size
allowance without raising the ordinary JSON-file or Lua-memory limits.
Sites keep their published version across reloads and bind previously
unversioned rows without replacing player facts. Back up the retained archive
with the database; newer content does not overwrite a site's older definition.




Every authored namespace has an append-only durable activation history. Before
opening its publication transaction, startup or reload durably writes immutable
files to `lua.content_pack_dir` (default `content-pack`). Each
`<lowercase-sha256>.json` file contains its namespace/version/schema/compiler
identity, original registration/source/data bytes and fingerprint. The digest
keeps the original format: each of compiler, namespace, version, registration,
source and data is prefixed with its unsigned 64-bit big-endian byte length.
Retained resolved snapshots stay inside the authenticated data bytes.
The database stores only identity/version/schema/compiler/SHA256, plus existing
activations and player facts. The same transaction appends an activation only
when the namespace's head differs. Repeating the same package adds no row;
returning to an earlier package adds a new ordered row. After commit the single
catalogue is updated, then the generation is swapped. A failed build, file
publication or transaction leaves the old catalogue and generation live.
An unreferenced file left by a failed transaction is harmless; do not prune
historical files referenced by any database identity.

At startup every stored identity and activation is loaded once, and every
historical file is authenticated against that database identity, whether or
not Lua is enabled. Entries share immutable bytes and compiled content through
`Arc`; subsequent package resolution performs no filesystem or SQL access.
When Lua is disabled, the catalogue still validates retained identities and sovereignty recovery still
runs, but current content and development indices are unavailable; ordinary
scheduler, progress and rollover jobs continue. Disabled mode does not compile
Lua policy semantics, and no VM calls, authored policy pins or script events are
started. The
publication step is the only runtime writer: after its transaction commits it
installs the new packages and appended activations into the catalogue, then
swaps the generation; a failed commit changes nothing. Packages are validated
once when they enter the catalogue. Missing, corrupt or wrong-identity files
fail startup naming the exact namespace/version, even when disabled. Restore
the matching authenticated file from backup; there is no latest-version or
database-payload fallback. Frozen adaptation catalogues and other resolved
snapshots reopen without being reinterpreted against a later SDE. Pure authored
policies use their retained source and original compiler; activation may still
validate current SDE references. See [setup](setup.md#retained-lua-content-pack-upgrade)
for the required legacy payload export and explicit cutover.

The required `auto_killmarks` authored package defines final-blow eligibility,
victim group exclusions, natural source and physical-hull lifetime rules. A
loss pins the admitted policy before its transaction and keeps that decision
across retries and reconciliation. Disabled or unavailable policy allows the
loss without an award and does not backfill it later. Retain the namespace's
package decoder and activation history with the database.

The required `ship_loss` package fixes the per-unit drop rule, exclusions and
absolute debris lifetime. A loss pins its admitted version before settlement;
retries do not redraw under a later package. Missing or invalid required content
is not treated as a destroy-everything policy.

Direct edits to the tables outside publication take effect at the next
restart. Retained adaptation definitions can be built without a Lua VM, but
the ordinary server requires Lua enabled for its gameplay content policies.

The shipped `ship_adaption_mgr.lua` uses the generic context operations:

```lua
local revision = ctx:content_snapshot('ship_adaption')
return ctx:content_commit('ship_adaption', revision)
```

The snapshot is a coherent integer revision for the authenticated request;
commit consumes its original method and typed arguments. Reads send their
notification and return `None` without writing. Mutations plan outside locks,
then perform one admitted atomic operation. The original absolute deadline
limits planning and starting an owned operation. Once started, the owned
operation completes even if the caller times out or disconnects; read back its result instead of
automatically replaying it. A publication before admission causes a conflict;
an already admitted operation finishes with its pinned generation.

The script claims only `fetch_tree_data`, `fetch_missions`, `fetch_user_data`,
`InjectChips` and `call_chip_exchange`. Injection checks physical custody and
uses the injector's SDE dogma target and units per item to credit a distinct
virtual currency with checked multiplication. Exchange accepts only quoted types
and eligible issuers, using a corporation quote then the dataset default;
nonpositive or overflowing totals are refused. There is no ISK grant. Unlock,
assignment and QA finish remain no-effect refusals: nodes, tasks and effects
are not implemented. No Lua work is added to tick, hit, module or NPC paths,
and this package claims no progress observer.

The shipped daily-goal package (`daily_goals.lua` and
`content/daily_goals/`) registers `Assign`, `Match`, `Cascade` and `Project`
against the original server-authored JSON. Its six exact gateway claims use
`ctx:content_read("daily_goals")` for the three reads and
`ctx:content_commit("daily_goals")` for redeem, paid completion and QA
progress. Each call admits one fixed, typed native operation scoped to the
authenticated request and returns an opaque invocation-bound token, not the
native response. The handler must return that token unchanged after exactly one
matching call; an error, second call, wrong mode or namespace, missing call,
or foreign token rejects the request without starting the operation. The input
is protobuf TEXT for inspection, while the public gateway remains binary.
After successful admission Rust starts the operation and returns its native
response; typed business failures remain unchanged. Once started, the owned
operation completes even if the caller times out or disconnects; before
admission no operation runs. Read back state rather than blindly retrying.
This is not an arbitrary effects DSL. Natural progress resources are obtained
by Rust through `World` outside locks, not exposed to Lua. Activation checks producer capabilities before accepting playable pools,
and retained periods resolve their immutable original policies. See
[daily goals](features.md) for assignment and reward rules and
[remote services](remote-services.md#daily-goals) for the exact claims.

Script names are file stems and must be unique across all roots. Duplicate names
fail startup or reload, reporting both source paths. Settings and persistent
store namespaces remain keyed by script name, not by root. Set `[lua] enabled =
false` to disable Lua entirely. Only trusted operators should install scripts:
they can call the exposed game APIs. Each file gets its own global environment,
configuration table and persistent store. Native libraries, `io`, `debug`,
binary chunks, script-created coroutines and unrestricted operating-system
access are unavailable.

The available base globals include `assert`, `error`, `ipairs`, `next`, `pairs`,
`pcall`, `xpcall`, `select`, `tonumber`, `tostring`, `type`, `rawequal`,
`rawget`, `rawlen`, `rawset`, `setmetatable`, `_VERSION` and `_G`. The
`math`, `string` (without `dump`), `table` and `utf8` libraries are available;
`os` exposes only `time`, `clock`, `date` and `difftime`.
`collectgarbage` permits only `"count"`. Modules use the same environment.

`pcall` and `xpcall` preserve ordinary Lua protected-call behavior, including
multiple return values and `xpcall`'s error handler, and support asynchronous
host calls. Typed instruction and time execution-budget failures are rethrown:
they cannot be caught by either function, and an `xpcall` handler cannot
intercept them. `require` also propagates these failures. Ordinary allocator
memory-limit errors may be caught with normal Lua semantics, but the memory cap
remains enforced for subsequent allocations. These protected calls do not
expose coroutine, native-library or additional operating-system access.

## Registration

```lua
register.rpc("exampleSvc", "GetAnswer", function(ctx, args, kwargs)
    return eve.int(42)
end)
register.command{
    name = "hello", help = "Example", gm = true,
    fn = function(ctx, args) return "ok" end,
}
register.event("CharacterSelected", function(ev)
    log.info("Selected character " .. ev.char_id)
end)
register.intercept("exampleSvc", "RestrictedMethod", function(ctx, args, kwargs)
    if not ctx:is_gm() then
        return false, "TargetingAttemptCancelled"
    end
    return true
end)
register.tick{
    name = "maintenance",
    interval_ms = 100,
    fn = function(now_ms)
        log.debug("Tick at " .. now_ms)
    end,
}
```

RPC handlers receive the invocation context and typed tuple/dictionary wire
values. A `"*"` method matches unclaimed methods; returning Lua `nil` from a
wildcard falls through. Exact handlers must return an `eve` wire value. Command
arguments are Lua strings and commands return a Lua string. `gm = true` requires
GM privileges. Duplicate RPC or command claims fail startup or reload rather
than replacing another script. Claims, events and intercepts are logged and
listed; a detected `fixed::root` RPC overlap is also logged as replacing a fixed
answer, but this does not enumerate all modeled service overlaps.

Interceptors match an exact service/method pair, with no wildcard or argument
rewriting. They receive the same live context and typed arguments as an RPC.
Returning `true` permits the call; returning `false` and a client message
catalogue key denies it with `CallError::User` and an empty dictionary. An error
or malformed result becomes `Internal`. The example above uses an existing
catalogue key, not inline player-visible text. Duplicate interceptor pairs are
load errors naming both scripts, but an RPC may claim the same pair. Interceptors
run after retail cached answers, outside Macho control paths, and before Lua RPC
claims and Rust dispatch. Existing authorization still applies. Registration
does not validate names against a route catalogue: unknown pairs can register
but never fire unless a matching call is received. For market order policies,
use actual methods such as `PlaceBuyOrder` or `PlaceMultiSellOrder`.

## Events

`register.event(kind, function(ev) ... end)` subscribes to a known kind;
unknown kinds fail loading. The one argument is a plain table, not a wire
value, containing `kind` and the snake_case fields below. Resource facts include
historical nested tables as described below. There is no
invocation context: event handlers cannot use context-dependent mutators.
Asynchronous `world` and `store` functions remain available.

| Kind | Fields besides `kind` | When it fires |
|---|---|---|
| `CharacterSelected` | `user_id`, `char_id` | A character is selected |
| `CharacterLoggedOff` | `user_id`, `char_id` | A character logs off |
| `Undocked` | `char_id`, `ship_id`, `station_id`, `system_id` | A ship undocks |
| `Docked` | `char_id`, `ship_id`, `station_id`, `system_id` | A ship docks |
| `Jumped` | `char_id`, `ship_id`, `from_system_id`, `to_system_id` | A ship jumps |
| `ShipLost` | `char_id`, `ship_id`, `type_id`, `system_id` | A ship is lost |
| `NpcKilled` | `char_id`, `npc_id`, `type_id`, `system_id` | A pilot kills an NPC |
| `ItemsMoved` | `char_id`, `item_id`, `from_location_id`, `to_location_id`, `quantity` | An inventory move commits |
| `WalletChanged` | `owner_id`, `account_key`, `balance`, `delta` | A wallet change commits |
| `SkillTrained` | `char_id`, `type_id`, `level` | A completed skill level is persisted |
| `SkillStateChanged` | `char_id` | Free skill points, extraction or GM changes persist a trained skill change |
| `MarketOrderPlaced` | `char_id`, `order_id`, `type_id`, `quantity`, `price`, `is_buy` | A market order is placed |
| `MarketOrderFilled` | `order_id`, `buyer_id`, `seller_id`, `type_id`, `quantity`, `price` | A market order is filled |
| `MissionAccepted` | `char_id`, `agent_id`, `mission_id` | A mission is accepted |
| `MissionCompleted` | `char_id`, `agent_id`, `mission_id` | A mission is completed |
| `BallparkBound` | `char_id`, `system_id` | A pilot binds to a ballpark |
| `Targeted` | `char_id`, `by_ball_id`, `system_id` | A player or NPC completes a lock on a piloted ball |
| `Damaged` | `char_id`, `ship_id`, `attacker_ball_id`, `system_id` | Damage removes shield, armor or structure from a pilot's ship |
| `ModuleCycleEnded` | `char_id`, `module_item_id`, `effect_id`, `outcome` | A module cycle ends |
| `WarpArrived` | `char_id`, `system_id` | A piloted ball changes from warp to stopped |
| `OreMined` | `char_id`, `ore_type`, `context`, `slices` | Delivered ore or ice |
| `GasHarvested` | `char_id`, `gas_type`, `context`, `slices` | Delivered gas |
| `ManufacturingInstalled` | `char_id`, `job_id`, `owner_id`, `owner_is_corporation`, `product_type`, `runs`, `scheduled_quantity`, `facility_id`, `occurred_at`, `context` | A manufacturing job is installed |
| `ManufacturingDelivered` | `char_id`, `installer_id`, `job_id`, `owner_id`, `owner_is_corporation`, `product_type`, `quantity`, `facility_id`, `output_location_id`, `occurred_at`, `context` | Manufacturing output is delivered |
| `SignatureResolved` | `char_id`, `site_id`, `signature_id`, `signature_type`, `archetype`, `dungeon_type`, `occurred_at`, `context` | A signature is first resolved |
| `WreckSalvaged` | `char_id`, `wreck_id`, `wreck_type`, `occurred_at`, `context` | A wreck is salvaged |
| `ContainerHacked` | `char_id`, `container_id`, `container_type`, `site_id`, `archetype`, `hack_kind`, `occurred_at`, `context` | A container is first hacked |
| `LoyaltyPointsEarned` | `char_id`, `issuer_id`, `amount`, `reason`, `occurred_at`, `context` | Ordinary loyalty points are earned |

Resource `context` contains optional `corporation_id`, `alliance_id`, `faction_id`,
`ship_id`, `ship_type_id`, `system_id`, `station_id` and an `origin` string
(`natural`, `gm`, `qa`). Missing values are nil. Mining `slices` is a 1-based
array of tables containing `log_id`, `occurred_at`, `quantity`, and total
`volume_m3`; filter each slice by its own FILETIME before summing.
`hack_kind` is `data` or `relic`; ordinary loyalty earning `reason` is
`mission_reward`. Only positive natural mission rewards from non-Heraldry
issuers emit it; GM adjustments and store purchases do not. Salvage emits only
after a successful wreck claim, not on failed or repeated cycles.

`type_id`, `mission_id`, `level` and `account_key` are i32; quantities and
other IDs, including `effect_id`, are i64. Monetary event fields use exact
server-side amounts but are exposed to Lua as numbers and can lose precision
at large magnitudes. `is_buy` is boolean, and `outcome` is a string.

`ModuleCycleEnded.outcome` is `completed`, `target_lost`, `out_of_capacitor`
or `cargo_full`. One repeated module interval emits one event. A weapon bank
emits one event for each module in its captured activation snapshot. A mining
cycle emits `completed` only after its transaction commits.

Database-backed events are dispatched after COMMIT. Actor-only events are
enqueued after the authoritative actor transition. Consumers should wait for
the relevant event and read visible state rather than assume an accepted request
has completed.
`WalletChanged` carries the exact committed balance and signed change internally,
including the actual difference for GM `setisk` and `addisk`. Its Lua `balance`
and `delta` fields remain numbers, projected without the client wallet display
cap. Large values can lose cents or other low digits to IEEE floating-point
precision; Lua arithmetic is not an exact wallet ledger. Durable schema 2
stores these two fields as exact decimal strings, independently of the Lua
projection. Arbitrary direct DAO writes are not globally captured as events.

`NpcKilled` confirms destruction and identifies the known killer; it is omitted
when the killer is unknown. It is emitted before reward processing and does not
guarantee a successful reward or wreck. NPC kill rewards are not atomic; a failed reward after a kill can leave a partial payout.

`ItemsMoved` covers inventory moves, not every economic stack delta.
`SkillTrained` is emitted lazily when completed levels are persisted, not by a
wall-clock timer.
`SkillStateChanged` invalidates the current trained skill state; it is not a
`SkillTrained` completion. Adding unallocated skill points or changing expert
system grants does not emit it.

Transaction dispatch remains synchronous: after successful COMMIT, events are
handed off in outbox order to one ordered channel runner started by `lua::start`.
Rolled-back or retried outboxes emit nothing. Each transaction's event order is
preserved; cross-operation wall-time commit order is not promised. Delivery is
asynchronous and need not finish before the caller receives its reply. The runner
processes events and their handlers sequentially, in script load and registration
order, with independent instruction and time budgets for each handler. Failures
are logged and later handlers continue; a subscriber cannot change the committed
operation's reply. When Lua is disabled, there is no runner and events are dropped.
The event queue is best-effort and process-local, not durable across a restart.
The source transaction also journals durable outbox events for server progress
consumers; replaying those receipts does not enqueue Lua events again. Targeting,
damage, module-cycle completion and warp arrival remain live-only. Some older
standalone event producers still use the process-local channel and are not
journaled.
Each event snapshots the registry when processing starts, retaining that generation
for all its handlers even if a reload occurs.

## Periodic ticks

`register.tick` registers a process-local periodic handler while the top-level
script loads. Its nonempty `name` must be unique within that script, and
`interval_ms` must be an integer of at least 100 ms. The first invocation occurs
after one interval, not immediately. The callback receives Unix time in
milliseconds as `now_ms`; it receives no `ctx`, so context-dependent mutators
are unavailable.

Ticks are not durable and do not survive a process restart. The runner executes
events and ticks sequentially, with the existing independent instruction and
time budgets for each invocation. Missed intervals are skipped rather than
queued or replayed; skip batches are warned and their counts appear in
`/lua list`. Split work that exceeds the budget into bounded chunks, keeping a
cursor between invocations; persist the cursor in `store` if it must survive
restarts.

On a successful reload, the runner adopts the replacement generation, retires
the old schedules and starts the new schedules. An already-running invocation
may finish within its existing budget; after the runner adopts the replacement,
no old tick callback starts. A failed reload leaves the current generation and
its schedules intact.

## Wire values and context

Construct wire values with `eve.none`, `eve.int(n)`, `eve.float(n)`,
`eve.bool(b)`, `eve.str(s)`, `eve.unicode(s)`, `eve.tuple{...}`,
`eve.list{...}`, `eve.dict{key=value}`, `eve.keyval{key=value}`,
`eve.rowset(columns, rows)`, `eve.descriptor(columns)`,
`eve.crowset(descriptor, rows)`, `eve.instance(class, fields)`, or
`eve.reduce(callable, args, state)`. `str` is Python 2 bytes; use `unicode` for
player-facing text. Tuples and lists are distinct on the wire. Container members
must themselves be wire values, never raw Lua tables or scalars. Descriptor
columns are `{name, type}` pairs, for example `{{"itemID", "i8"}}`.
Incoming wire values support `:int()`, `:float()`, `:text()`, `:bool()`,
`:is_none()`, `:len()`, `:items()` and `:get(key)`.

`ctx.user_id`, `ctx.char_id`, `ctx.role`, `ctx:is_gm()` and
`ctx.session:get(key)` provide invocation data; session reads return a wire
value. `ctx:notify(event, ...)` takes wire arguments; `ctx:change_session(table)`
takes string keys and wire values. `ctx:bind(service, params)` returns a wire
callback. `ctx:user_error(name, dict)` raises a client error; its dictionary
values must be wire values. Uncaught typed host refusals also reach the client as
user errors with their message and full dictionary intact; other Lua errors are
internal errors. Context and session objects expire when the handler finishes or
is cancelled and must never be stored for later use.

### Sovereignty content

The shipped sovereignty RPC script claims four exact `sovMgr` reads, bound alliance structure/capital/prime reads, and capital selection/cancellation and prime writes. `ctx:content_snapshot('sovereignty')` and `ctx:content_commit('sovereignty')` use the authenticated original request; neither accepts arbitrary selectors or operations from Lua. Bound policy methods require exactly `Tuple(Int(allianceID), Int(1))`; reads/cancellation take no arguments and selection/prime writes take one integer, with no keyword arguments. Writes recheck the current executor-corporation director under canonical organization admission; reads require current alliance membership. Expired contexts and session identity changes cannot authorize writes.

The authored sovereignty policy package defines capital initialization/loss, seven-day pending choices, independent thirty-day appointment/loss cooldowns, prime hours 9 through 21 with a forty-eight-hour delay, symmetric eighteen-hours/ADM daily windows, and self-destruct rules. These values exist only in versioned Lua/JSON, compiled into immutable typed package values; there are no Config/environment overrides or fallback policy. Low-frequency plans run before locks; actor capture cycles read cached projections and make zero Lua calls. Pending decisions and windows retain their original package versions. Old retained packages without council capability remain usable only for their original Hub obligations, never as substitute council policy. Package versions are immutable; a failed reload preserves the complete previous generation.

The initial prime hour is the server-authored noon UTC value in the package, not a reconstructed retail default. Existing stored prime hours are retained; subsequent player choices use the delayed transition.

The initial claim-day window is prepared from the actual new claim time and ownership epoch, current index projection, resulting capital status and initialized prime hour, then saved with the claim and its jobs in the same transaction. Claiming inside that window makes its remaining interval immediately vulnerable; claiming outside does not admit enemy capture. This initial-day snapshot is the exception to the usual previous-day prime freeze, not a reason to recompute an existing frozen window or change the following day's freeze schedule.

Campaign policy in the same sovereignty package owns the forty-eight-hour reinforcement delay, four initial nodes, seven integer score units per node, sixty initial defender units, five-minute growth attempts with probability 0.2, and the five-per-system/twenty-total live-node limits. The closed Lua planner receives a frozen defender-day window, ordered legal system/count candidates and stable entropy supplied by Rust; it chooses the reinforcement offset and eligible spawn system. Plans run only at low-frequency boundaries outside locks. Rust retains the immutable typed parameters, persistent seed/ordinal/deadlines, source Hub epoch/ADM, score arithmetic, actor capture and transactional victory/cleanup. Entosis capture durations and passive regeneration are read from the startup static components, including the unpublished server-spawned Structure Command Node; the beacon is not substituted. Historical packages without campaign capability remain valid for their original obligations but cannot start a campaign. Retain each campaign's authenticated package across reload and restart; missing historical content is an error, not a current-policy fallback.

The separate sovereignty-indices package combines server-authored Lua policy
with the external dataset. The expanded sovereignty council is a new package
version; retained original version-one obligations remain readable. Activated historical packages are retained for replay,
including when the current root no longer contains the dataset. A missing host,
never-activated capability or missing retained package is unavailable; invalid
available data is an error, not an omitted or fabricated multiplier.

Startup recovery validates referenced packages before opening Hub admission, advances existing due capital/prime obligations at actual processing time, restores durable daily freeze jobs, cancels unfinished self-destruct requests and reanchors capture without offline progress. It never recreates a cancelled singleton selection. With Lua disabled, persisted current/pending capital and already-frozen windows remain readable; policy-dependent jobs remain pending and new policy operations are refused. Shutdown closes admission before the existing market fence drains. For rollback, preserve a mutually compatible server binary, database and every referenced authored policy package; an older binary or database alone is not a safe rollback.

Capture business inputs are frozen for transaction retries. Organization invalidation timestamps are sampled after mutation under the canonical organization ordering lock on each attempt, and roll back with that attempt. Checkpoints validate the complete historical contributor proof; bounded retained history freezes unresolved progress rather than discarding proof. Dirty targets are coalesced per system into a guarded transaction per interval, not a global batch. General module fuel consumption uses effective dogma attributes 713 and 714 and retains the existing single in-space fit load per cycle.

## Persistence and configuration

`store.get(key)`, `store.get_many(keys)`, `store.set(key, value)`,
`store.delete(key)` and `store.keys(prefix)` operate only on the current
script's keys. `store.get_many` takes a dense 1-based array of string keys and
returns a key-to-typed-value table in the same namespace as `store.get`.
Missing keys are absent from the table (indexing them returns nil). The read
uses one database statement, including for an empty array; decoding, size
limits and errors match `store.get`. For example:

```lua
local values = store.get_many({"cursor", "enabled"})
local cursor = values["cursor"] -- nil if absent
```

Values may be booleans, finite numbers, UTF-8 strings, nested string-keyed
tables or contiguous 1-based arrays. Nil is not a stored value. Mixed or sparse keys, cycles, functions,
userdata and non-finite numbers are rejected. An empty Lua table is stored as an
object. Nesting is limited to 64 levels; the encoded value cannot exceed
`lua.store_value_limit_bytes` (default 65536). Keys are returned in sorted order.
The table is server-owned; scripts cannot issue SQL. Reload retains stored values.
`store.set` and `store.delete` are single database statements. If a call times
out while one is awaiting the database, it may still have committed; a timeout
does not promise rollback.
`config` holds the script's own `[lua.scripts.<filename>]` TOML settings.

`messages.motd_help`, `messages.motd_saved` and `messages.motd_empty` are the
shipped MOTD messages. Player-facing text from custom scripts should follow the
server's localization policy.

## Other host functions

`log.info`, `log.warn` and `log.debug` take a string and attribute it to the
script. `time.now_filetime()` returns Windows FILETIME; `time.now_ms()` returns
wall-clock milliseconds; `time.now_tick(system)` reads the running system actor's
destiny clock and errors if the actor is not running. `sde.type(id)`,
`sde.attribute(type_id, attribute_id)`, `sde.group(id)`, `sde.category(id)` and
`sde.system(id)` read startup data; missing records return nil. `world.ball(system,
id)` returns a copied snapshot or nil; `world.balls(system, {category_id=...,
group_id=...})` returns matching sampled ball snapshots. The filters are optional
and combine with AND; a missing actor returns an empty sequence without loading
the system. `world.celestials(system)` and `world.asteroid_belts(system)` return
SDE records with `id`, `type_id`, `group_id` and three-element `position` arrays.
Missing optional SDE values are nil, and these reads do not start an actor.
`world.notify_pilot(character, event, wire_args)` sends a typed notification.
The type snapshot contains `type_id`, `group_id`, `category_id` and `name`;
group contains `category_id` and `name`, category contains `name`, and system
contains `solar_system_id`, `name` and `constellation_id`. Attribute returns
a number or nil. A ball snapshot contains `id`, `type_id`, `owner_id`,
three-element `position` and `velocity` arrays, and `radius`.

`world.schedule(system, delay_ms, op, args)` asynchronously enqueues a Rust
actor timer and returns whether the running actor accepted it; a missing or
stopped system returns false and is not loaded. Acceptance does not mean the
operation has completed. Supported operations are:

- `notify`: `{character=id, event=name, args={wire_values...}}`, with a
  contiguous typed wire-value sequence.
- `remove_ball`: `{id=ball_id}`. Scheduling raises an error for a persistent
  ship hull. If the ball becomes a persistent ship hull before the timer runs,
  removal is refused and a warning is logged. Temporary balls and drones remain
  eligible; this operation does not provide durable ship destruction.
- `spawn_npc`: `{type_id=id, corp=id, position={x,y,z}, aggro_target=id_or_nil}`.
  The type comes from the SDE and the coordinates must be finite. Spawning is
  deferred outside the actor; failures are logged asynchronously.

`world.ball` samples the current interpolated position between destiny ticks.

## Simulated pilots

`pilots` creates and controls persistent characters for the server's simulated
pilot account. It cannot control a character from a player account.
The server initializes this account with the same unlimited Omega authority as
normal registration. On startup, a missing authority for an existing service
account is restored without changing any existing grade. A conflicting player
account is rejected and left unchanged.

### Lifecycle, identity and list

`pilots.create{ name, race_id, bloodline_id, ancestry_id, gender_id, school_id,
station_id, balance }` creates a pilot and returns its character ID. `ancestry_id`,
`school_id` and `station_id` are optional. `station_id` is checked against static
data. First online preparation grants the normal rookie ship and fitting.

`pilots.online(character_id)` runs normal login preparation and returns `true`
for a new online transition or `false` when already online. `pilots.offline(
character_id)` performs normal departure cleanup and is harmless for an offline
pilot. An online simulated pilot appears in Local and the other system chat
channels, and in the station guest list while docked. Online, offline, dock and
undock transitions update the same presence as connected pilots.

`pilots.identity(character_id)` returns `{char_id, corp_id, ship_id, station_id,
system_id, online}`. Fields without a value are nil. It does not grant a ship or
bring the pilot online. `pilots.list()` returns every simulated pilot, online or
offline, as `{id, name}` records ordered by ID.

### Entering space

When an online simulated pilot enters space through login or undocking, the
server initializes the normal asteroid fields for that system. Persisted rocks
and normal belt growth and regrowth rules apply.

### Spatial operations

Spatial mutations require an online simulated pilot and its active in-space
ship. `pilots.undock(character_id)` and `pilots.dock(character_id, station_id)`
use the normal undock and dock rules, including docking range and weapons-timer
checks. They return no value.

`pilots.stop(character_id)`, `pilots.orbit(character_id, ball_id, range)` and
`pilots.approach(character_id, ball_id)` use normal ship movement. `range` must
be finite, non-negative and representable as a 32-bit float. `pilots.warp_to(
character_id, {x, y, z})` warps to finite coordinates. `pilots.warp_to_ball(
character_id, ball_id)` uses normal warp-in rules for an existing, uncloaked ball
in the pilot's system, or the pilot's own ship. These calls return no value and
do not move another pilot's ship when no matching actor exists.

### Targets and modules

`pilots.lock_target(character_id, ball_id)` requests a normal target lock. It
returns after the request is accepted, not after the lock completes. The lock
completes after the normal lock time, and activation on that target is refused
until then. `pilots.unlock_target(character_id, ball_id)` cancels a pending lock
or removes a completed one. Both require the online pilot's active in-space ship.

`pilots.activate(character_id, module_item_id, target_ball_id_or_nil,
repeat_or_nil)` and `pilots.deactivate(character_id, module_item_id)` use the
module's named SDE default effect. `repeat` defaults to `0`. Normal ownership,
fitting, targeting, capacitor and effect checks apply. A module with no named
default effect is refused. Deactivation normally completes the current cycle.

### Inventory, market and skills

`pilots.move_item(character_id, item_id, container_id, flag_or_nil,
quantity_or_nil)` uses normal inventory movement and returns no value. The
pilot must be online. Its current station ID selects its personal hangar; another
container ID selects an item container. IDs must be positive, `flag` non-negative
and a supplied quantity positive and representable as a signed 64-bit integer.

`pilots.sell(character_id, item_id, station_id, price, quantity, duration)`
places or fills a normal sell order and returns whether anything was sold or
listed. The pilot must be online. Price must be finite and positive, and quantity
must be positive and representable as a signed 64-bit integer. `duration = 0`
requests immediate matching. A missing item is refused. Normal station,
duration, ownership, skill, price and matching rules apply.

`pilots.skill_queue(character_id)` works online or offline and returns ordered
`{type_id, level, position, start_sp, dest_sp, start_time, end_time}` records.
`position` is zero-based and optional times are nil. `pilots.save_skill_queue(
character_id, queue)` works online or offline. `queue` is a dense one-based
sequence of records containing only integer `type_id` and `level`; an empty
sequence clears the queue and cancels its completion job.

`pilots.skills(character_id)` works online or offline and returns records ordered
by `type_id` as `{type_id, level, skill_points}`. These are the persisted skill
levels and points used by skill-queue validation.

### Reads and timeouts

`pilots.condition(character_id)` returns `{shield, armor_damage, hull_damage,
capacitor}`, or nil when no ship condition is available. It does not require an
online pilot. `capacitor` is nil without an in-space snapshot, including while
docked. `pilots.targeters(character_id)` returns incoming targeter ball IDs and
returns an empty sequence without the pilot's active ship actor. Use the world
reads above and the game-data reads below for other state.

Pilot functions are asynchronous and need no live call context. A mutating pilot
operation that has started completes even when its Lua call times out. Do not
blindly repeat a mutation after a timeout: read state or wait for relevant events,
such as `pilots.list()` after a timed-out `pilots.create`. Presence is
process-local; see [Known limitations](limitations.md).

## Game data

Reads are asynchronous: `dao.wallets.balance(character)`,
`dao.items.by_owner(owner)`, `dao.items.by_location(location)`,
`dao.items.in_hangar(character, station)`, `dao.characters.get(character)`,
`.name(character)`, `.ship(character)`, `dao.skills.levels(character)`,
`dao.corps.of(character)`, and `dao.standings.get(character, from)`.
`dao.market.bids(station, type_id)` and `dao.market.asks(station, type_id)`
return all positive remaining-volume orders of that side and type at one station
as `{order_id, price, volume_remaining, min_volume, range}` records. They are
station-local order-book reads, not regional executable-order searches.

Item reads return arrays of tables with `item_id`, `type_id`, `owner_id`,
`location_id`, `flag_id`, `quantity`, `singleton`, `group_id`, `category_id`,
and optional `custom_info`. `in_hangar` returns only the character's personal
hangar items in that station. Character `get` returns nil when absent or a table
with `name`, `corporation_id`, `race_id`, `bloodline_id`, `ancestry_id`,
`school_id`, `gender_id` and `created`; `name`, `ship`, `corps.of` and
`standings.get` return nil when absent. `skills.levels` returns a
type-ID-to-level table. Wallet balance is an uncapped number and can lose
precision at large magnitudes. Wallet credit and debit accept numeric ISK and
convert it to checked, rounded cents at the wallet boundary. Item-move
quantities must also fit a signed 64-bit inventory quantity.

Mutators require the live invocation context as their first argument:

- `dao.wallets.credit(ctx, character, amount)` and
  `dao.wallets.debit(ctx, character, amount)` return nil.
- `dao.items.create(ctx, owner, location, flag, type_id, quantity)` creates or
  merges a stack and returns nil.
- `dao.items.move(ctx, item, container_item, flag_or_nil, quantity_or_nil)`
  returns the destination item ID or nil.
- `dao.items.delete(ctx, item)` applies the caller's trash ownership and
  active-ship policy; returns nil when deleted and raises `CannotTrashItem`
  when refused.
- `dao.mail.send(ctx, recipient_ids, title, body, list_or_nil, corp_or_nil,
  reply_to_or_nil, forwarded_from_or_nil)` returns the message ID. Mailing
  lists remain unsupported; corporation mail follows the native service policy.
- `dao.standings.set(ctx, character, from, value)` returns nil; standings must
  be finite and between -10 and 10.

IDs and quantities must be positive and amounts finite and positive. Mutations
use the server's service operations and transaction/outbox rules. Once a
multi-step mutation has been dequeued, the execution deadline cannot interrupt
its transaction and post-commit effects: it finishes before a timeout is
reported, and the script is not resumed after its deadline.

## Corporation project content

Authored Lua/JSON supplies matching policy and content; Rust owns authenticated operations, exact money, durable rights, custody and progress mechanics. Existing projects and receipts retain their original policy and content version across reload and restart, including terminal projects with unpaid rights. Startup loads the retained versions; a missing retained package fails explicitly rather than acknowledging a fact under the current policy. Policy preparation runs outside economic, admission and database locks.

## Workforce content

`workforce.lua` registers the `workforce` namespace and the four exact
Hub-workforce gateway claims. `content/workforce/data/policy.json` is the sole
source-count policy: its version-one limit is three importing sources.
`content/workforce/policy.lua` compiles it into the Registry's immutable typed
`Policy`; neither Config nor environment variables override these terms.
The existing package archive retains registration, policy source, authored JSON,
compiled values, compiler identity and fingerprint. Reopening checks that the
same source reconstructs the same projection.

Gateway reads invoke `context:content_read('workforce')`; Configure invokes
`context:content_commit('workforce')` exactly once. The scoped host executes the
captured Rust operation with its authenticated identity, not Lua-supplied Hub
ownership, amounts or roles. Policy preparation happens before organization,
system and orbital locks. The shared engine owns network reachability, both-end
configuration changes, checked capacity arithmetic, SQL and post-commit notices.
No Lua executes in actor timers or inside a workforce transaction.

The startup catalogue also decodes the authenticated compiled policy without a
VM. When Lua is disabled, persisted configuration/state queries and mechanical
revocation/recovery remain real; new Configure requests do not bypass the
disabled content host. Definition publication prelocks the affected network
before settling skyhook rows and reconciles capacity in the same transaction.

## Sovereignty upgrade content

`sov_upgrades.lua` registers the `sov_upgrades` namespace and exactly six upgrade
and fuel gateway requests. `content/sov_upgrades/data/policy.json` contains the
public catalogue and the explicitly authored private spawn policy; its closed
Lua `Compile` selects forward-priority, local-only resource conversion.
There are no Config or environment overrides for costs, effects or site rules.

The shared Registry compiles published SDE type names, dogma attributes and
explicit dungeon selectors into one immutable `Definitions`. Publication rejects
missing or ambiguous type references and missing playable layouts, including
references still needed by retained upgrade versions. The normal package archive,
compiler identity, fingerprint, activation history and Catalogue retain both the
authored JSON/source and the resolved projection. Restart and disabled-Lua reads
restore the authenticated mechanical projection without Lua, filesystem fallback
or static SQL. Existing sites retain their own dungeon content version.

Read claims use `context:content_read('sov_upgrades')`; configuration, destruction
and fuel deposits use `context:content_commit('sov_upgrades')` once per request.
The captured Rust operation validates current ownership/ACL and changes real
assets, exact fuel phases and allocation atomically. Lua cannot supply authority,
recipients or an arbitrary effect callback. A disabled host does not authorize
new writes; it does preserve real reads, fuel settlement and effect recovery.
No Lua runs in actor timers, combat, module cycles, mining or NPC decisions.

See [sovereignty upgrade content](sov-upgrades-content.md) for the public sources,
all six families, original probability/geometry policy and fuel-display boundary.

## Carrier fighter policy

The bundled `fighter_mgr.lua` owns all eleven `fighterMgr` claims, including
ability activation/deactivation and the per-charge rearm quote. Its read-only
snapshot and typed `ctx:fighter` operations use the same admitted registry;
native mutation does not accept a caller-selected content version or effect.
The bridge authenticates the current character and selected carrier, decodes the
entire public argument shape before mutation, and returns per-fighter ability
outcomes. The actor owns slot generations, target/control fences, native effect
execution and first-success expenditure. Lua does not run per-hit damage or
periodic ability ticks.

Published carrier definitions retain their original slot, operand and policy
metadata; retained custody and lifecycle operations use their original package
authority rather than rereading current content on every tick. Member HP and
resources use the native checkpoint and receipt paths, not a second Lua store or
transaction framework. Kamikaze source loss must be proven committed before its
original once-owned continuation can attempt target damage; later target failure
does not refund the source, and restart never replays the attack. Its unlimited
terminal slot gets only native success notifications, not a dead-member charge
write or a recreated timer. This source routing is not runtime or complete-client
acceptance. POS-shield launch and ability restrictions are explicitly deferred
until the real POS-shield implementation; the metadata field is not a live check.

## Limits and administration

Defaults are 64 MiB VM memory, 1000 ms and 5,000,000 instructions per call,
with an instruction hook every 1000 instructions. Configure these with
`memory_limit_mb`, `call_budget_ms`, `call_budget_instructions` and
`instruction_hook_interval` under `[lua]`. Do not raise the call budget to
process every pilot each tick. Persist a cursor in `store` and process a bounded
slice per tick instead. `/lua list` shows each script's canonical root, RPC and
command claims, events, intercepts, ticks with their intervals and skip counts,
and limits; `/lua reload` builds a fresh registry and swaps it only on success.
In-flight handlers retain their old registry; Lua globals reset, but stored
values survive.
The shipped `/motd` command is GM-only:
`/motd set <text>` saves a message and `/motd` reads it. `CharacterSelected`
sends the saved message to the registered pilot on both docked and space logins.

The bundled `fixed_answers.lua` claims five reference methods. The client reads
the information-gathering keyval when that service starts. Character rename
details are requested only when the rename feature is enabled; localization
QA-wrap requires the QA role, and text changes require an unpackaged client
with localization hashes. The anti-cheat canary query requires its feature
switch. These conditional claims are not evidence that five calls occur in
every login or docking walkthrough.

Test scripts against representative typed arguments, malformed inputs and resource
limits, and run the release tests. The persistent store database fixture requires a
separate initialized PostgreSQL database; see its test for the explicit environment
variable. Validate player-visible behavior with the real client.

## Organization governance policy

`alliance_governance.lua` registers the required `alliance_governance` package.
Its `content/alliance_governance/policy.lua` compiles the authored
`data/policy.json` once per generation into typed Rust values. Requests pin and
admit before database/economy locks; transactions execute no Lua.

| Content (Lua and JSON) | Engine (Rust) |
|---|---|
| Creation and per-corporation maintenance fees, SCC creditor, period and grace durations | Current DB executor/CEO/director authority, precise wallet debit and existing bill claim |
| One-member strict-majority voting and retain-or-earliest-continuous-member succession | Serialized support changes, membership history, session/chat and space-law publication |
| Existing CEO personal-share threshold and sanctioned-action window | Existing election and sanction state machines, including unchanged failure/tie semantics |
| Period defaults (30 days, zero grace) | Unique period ledger, member-count amount snapshot, restart catch-up and resumable all-member/Hub closure |

Defaults are 1,000,000,000 ISK creation, 2,000,000 ISK maintenance per member
corporation, five percent CEO candidacy shares and seven days for applicable
sanctioned actions. Changing a package affects subsequent decisions and periods;
already-issued bill amounts/deadlines and stored action expiries remain facts.
The first invoice records one immutable membership baseline under alliance
admission. Later invoices reconstruct their start-time membership from that
baseline and new admission-serialized events; event floors never roll forward
on delayed issuance. Legacy employment dates are not rewritten or arbitrarily
ordered. An existing alliance with no maintenance periods starts billing now,
not at its historical creation date; a new alliance still issues its first
invoice in the founding transaction. Physical Hub cleanup and final bill
cancellation hold the economy guard before organization admission.
The former `corporations.vote_action_window_secs` setting is removed; delete it
from deployment configuration rather than leaving a second policy source.
