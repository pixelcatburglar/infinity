# Sovereignty infrastructure and workforce

Orbital skyhooks are corporation-owned physical items with a real reagent silo on reagent-producing planets. Their independent ownership is persisted in `game.skyhooks`; a Hub claim, transfer, loss, final self-destruction or campaign defeat does not give away or delete skyhooks. Those ownership boundaries prepare retained resource identities before taking economic or organization locks and settle existing production inside the same transaction before changing Hub ownership. Self-destruct scheduling/cancellation and recovery notifications are not ownership boundaries.

Existing planetary customs-office conflicts are refused without changing either asset. Customs-office replacement and migration of its planetary-industry inventory/taxes belong to the planetary-industry feature; a nearby office is never guessed away or silently destroyed.

Local power and workforce capacity comes from every valid active skyhook in the system, independently of its owner's alliance. Acquisition changes the asset, management, ACL and reagent rights; it does not create or remove that local capacity. A Hub resource read still requires a valid Hub and its normal authorization.

## Personal mercenary dens

The den economy is separate from corporation-owned skyhooks. A pilot deploys a
personal den with `ship.Drop` beside an eligible online skyhook at a temperate
planet; one den occupies a skyhook. Deployment checks the actual account
subscription grade and grace, effective skill including expert systems, personal
limit, placement and source inventory. The current and absolute limits share
the same authority as deployment. A refused deployment preserves the item.
The two published types, Mercenary Den (85230) and Seneschal (85980), use their
own SDE dogma HP, resistances and ordinary shield regeneration, not a shared
copied combat profile. Activation takes 600 seconds; deployment and fitting
ranges are 1250 m and 3000 m respectively.

Versioned Lua and authored JSON define the economic policy, compiled and
validated into an immutable projection. Rust owns authority, transactions,
time settlement, combat and space; Lua has no SQL and is not run on hot ticks,
shots or module cycles. A den retains its policy identity and historical
terms; settlement at an actual content boundary uses the appropriate retained
version rather than retroactively repricing elapsed production.

Development and anarchy each advance one level per 17280 seconds, within
0-100. Their five domain stages are 0-19, 20-39, 40-69, 70-99 and 100.
Domain stage indices 0-4 are encoded as protobuf enum values 1-5; enum 0 is
unspecified. Anarchy consumes 0, 0, 10, 20 or 40 percent of the planet's true
workforce basis, reported as an absolute quantity. A stage or dependency change
settles the old segment and recomputes local harvest, the workforce network and
installed upgrade allocation in the same transaction.

The hourly production bands by development stage are `[65,100]`, `[68,105]`,
`[71,110]`, `[74,115]` and `[78,120]` units. The produced Infomorph
Decryption Key (85746) has volume 0.1 m³; 3000 m³ corresponds to a 30000-unit
soft cap on passive production. Persistent seed, ordinal and hourly phase make production deterministic:
completed ordinals are never rerolled, and evolution settles first when its
boundary coincides with a production tick. Catch-up splits at stage, pause,
version and extraction boundaries. Since each stage has a positive minimum yield,
a segment guaranteed to fill the remaining capacity can saturate directly while
advancing the entire ordinal; only the bounded tail needs individual draws.
Overflow from passive production is discarded, not accumulated. If a tactical
operation reward puts stock above the soft cap, passive production advances its
clock without adding stock until extraction brings the balance below the cap.

An offline skyhook pauses both evolution and production without losing phases
or stock. Permanent skyhook loss leaves a disabled orphan den physically present
with its personal owner and inventory, freezes both axes and withdraws workforce;
ordinary combat can still destroy it. Transfer changes `skyhook_owner`, not the
den's personal owner. Dependency state, enabled state, reinforcement and
extraction eligibility are distinct: offline or orphan status alone does not
forbid retrieval of existing stock. Extraction still requires the owner, completed
activation, no reinforcement, shield above 50%, range and legal ship capacity.
The actual integer debit and cargo insertion share a transaction; refusal does
not consume stock or create items.

Combat uses the existing condition and physical destruction authorities. A
reinforcement deadline is persisted as 24 hours plus uniform jitter from minus
to plus three hours. Reinforcement pauses evolution but not production; normal
shield recovery applies, and destruction resolves the personal victim once.
The official destruction policy gives the contained infomorphs a 50% chance
to drop. Actual stock is handled as one stack by the shared ordinary persistent
debris path; the drop-or-destroy outcome is transactional and deduplicated,
not an independent roll for each unit.
The typed SDE `reinforce.emitAttack` fields provide the 95% shield threshold
and 60-second notice interval, preloaded into the actor rather than the JSON
economy policy. Ordinary hits test shield and time in the actor. An accepted
attack below the threshold and at least the configured interval after the last
notice queues one existing durable attack notification; the actor records the
enqueue time first. Without hits no timer generates reminders. Reinforcement
notification is separate.

This low-frequency durable notification edge, economy calendar settlement and
publication can perform database work. Ordinary hits, space ticks and module
cycles do not execute SQL or write condition on each repetition. Cold
lifecycle/repair endpoints use the existing cold exclusion only after verifying
the actor is cold; ordinary extraction, queries and hot combat do not acquire
the market lock.

The Seneschal's SDE description names a Deathless patrol response. Its first
accepted hostile hit creates a server-versioned defense group of one Angel
Zarzakh Dramiel (78891) and one Guristas Zarzakh Worm (78895). From birth until
the durable `patrol_triggered` commit, pending NPCs cannot be damaged or yield
rewards; after commit they attack only actual aggressors. A produced group
terminates on reinforcement exit, den destruction, system unload or restart
and is not replenished. The ordinary Mercenary Den (85230) has no patrol. These
are real SDE combat types, but the composition and trigger are server-authored
substitutes, not a claim of exact retail behavior.

## Mercenary tactical operations

The tactical-operations source is being developed separately from the den
economy above. The following is its intended contract, not a claim that the
complete implementation or any runtime scenario has been verified.

An eligible den is intended to generate offers every 72 hours, with at most
three nonterminal activities and expiry 96 hours after the offer. Starting an
activity does not extend its expiry. Full capacity skips that generation
ordinal; offline catch-up is bounded to still-valid offers. The
approved policy rotates template IDs 12356, 12367, 12368 and 12369 in
ascending order by generation ordinal modulo four, starting at zero; skipping
a full slot does not change the rotation. Each offer freezes its selection.
Temporary dependency downtime pauses generation and blocks Start, and
reinforcement also blocks Start; already started activities keep their
expiry. Each offer retains its content and reward version and a persistent
activity UUID. The owner starts it while undocked in the correct system; the
same UUID identifies the persistent instance and the external-activity warp
target. A real warp and acceleration gate lead to rooms only on actual
arrival. Gate admission uses the published
ship restrictions, not a cruiser-only approximation.

The client protocol also defines an expiry-change notice for an internal
administrative expiry modification. This server does not expose that internal
operation or invent a GM command for it; ordinary activity lifecycle notices
are Added, Started, Completed and Removed.

The intended playable catalogue includes dungeon templates 12356, 12367,
12368 and 12369. Their room layouts are source data; layout and type coverage
alone do not establish complete waves, loot or gameplay. The approved
server-authored R1 policy uses four ordered required-clear waves per template,
not recovered private spawn tables or evidence from the client default:

| Template | Entry → combat room | Required NPC waves (type × count) |
|---|---|---|
| 12356 | 30600 → 30601 | 86604 × 2; 86605 × 2; 86606 × 1; 86607 × 1 |
| 12367 | 30615 → 30616 | 86448 × 2; 86451 × 2; 86512 × 2; 86454 × 1 |
| 12368 | 30618 → 30617 | 86477 × 2; 86482 × 2; 86490 × 1; 86703 × 1 |
| 12369 | 30619 → 30620 | 86458 × 2; 86460 × 2; 86461 × 1; 86462 × 1 |

The NPCs use SDE combat data; category-2 spawn controllers are not NPCs.
The approved server-authored loot policy adds one Infomorph Decryption Key
(85746) to the persistent wreck for each unique death of boss 86607, 86454,
86703 or 86462, in the same death transaction; ordinary module and ammunition
sampling remains. This is not a recovered retail loot table or a fixed-value
guarantee, and replay must not reroll or duplicate the result.

The intended encounters use real rooms, waves and combat, with a contestable
beacon published on first entry. Completion follows required combat outcomes,
not a start flag or elapsed timer. The activity owner receives the settlement:
development increases by 10 and anarchy decreases by 20, subject to clamping;
if development was already at its maximum, the frozen reward is 350
infomorphs instead. The full 350 enters actual den stock in the same terminal
transaction, even above the passive-production cap: for example, 30000 becomes
30350. The recorded result and Completed notice report the actual 350, not a
clamped amount. Physical extraction and destruction use the actual stock and
conserve it. Settlement also recomputes affected workforce and upgrade
allocation. Every committed required target death counts, including a
third-party kill; activity rewards belong only to the owner, while ordinary
wreck loot retains its existing ownership authority.

Expiry, den destruction or dependency loss must close admission and clean only
instance-owned combat and scenery, without deleting player ships or taken
loot; players retain a safe exit. Cold recovery must retain the activity
identity, room, dead-wave state and terminal result without offline combat,
resurrection or duplicate rewards. Loading an active instance must restore the
original living members of previously started, uncleared waves before the
system is published; it must not require another arrival to recreate them or
start an unstarted wave. Within one process, the complete original sleeping
wave remains authoritative rather than being installed twice from persistence.
Static content is loaded into memory; combat ticks, hits and NPC cycles must
not add recurring database work.

## Workforce networks

The four Hub-workforce gateway operations expose persisted inactive, transit,
import and export configurations and the network's effective state. Reading
requires current same-alliance membership; editing requires current management
authority in the Hub's owning corporation. An edit updates the corresponding
source/destination configurations in one transaction; users do not have to race
two independent requests to establish a connection.

An importer selects at most three distinct source solar systems. Each exporter
has at most one destination. The export configuration's `amount` is **local
reserved capacity**, not a transferable balance. Available harvest above that
reservation can be exported; connected state reports the actual exported
quantity, while disconnected state reports its local reserve. Workforce is not
stockpiled, minted by queries or forwarded by transit Hubs. Power never crosses
systems.

Routes follow the SDE's actual stargate adjacency. Every intermediate system
needs a valid same-alliance Hub configured for transit; a geographic neighbor
without that authority is not a relay. Networkable queries exclude the caller's
Hub and include only actually reachable peers. Source/destination membership
and the entire affected closure are prepared before locks and rechecked under
the shared organization/ascending-system lock order.

Orbital activation/deactivation, resource-definition changes and Hub ownership
loss reconcile the affected network in the original business transaction.
Committed imports therefore disappear synchronously when a source or transit
route becomes invalid, rather than waiting for an asynchronous notice. Hub
ownership and epochs remain in the existing sovereignty authority; the network
does not create a population wallet or a second ownership model.

Configuration and state notices use the actual
`eve_public.sovereignty.resource.transfer.workforce.api` package. Their old/new
payloads share the query codec and reach authorized recipients through the
existing post-commit gateway outbox. These notices are ephemeral; reconnect and
restart recover the committed configuration and state through queries. Original
client consumer harnesses and real gateway scenarios are distinct from native
GUI or live client-transport acceptance.

## Installed upgrades and fuel

The versioned upgrade catalogue is compiled once by the existing Lua Registry.
An installation takes one real item from the pilot's active ship, under the
ordinary loaded-cargo checkpoint and exclusive structure-access reservation.
Position, current ship membership, live Station Manager authority, source
custody and guarded quantities are revalidated in the same database transaction.
Installed items cannot be read, moved, repackaged or destroyed through generic
inventory paths. Uninstall permanently destroys the installed item; it does not
return an item to the pilot.

An existing Hub retains its catalogue version for running fuel segments and
restart recovery. An explicit configuration save first settles those old terms,
then adopts the admitted current catalogue, so newly published upgrade types
can be installed without retroactively repricing elapsed time. Fuel reads,
deposits and external network changes do not silently change that identity.

Persistent list order is allocation priority. Installation has no maximum
potential-power cap. Online allocation walks forward once over real local power
and local workforce plus committed imports minus the network's reserved amount.
Mutually exclusive installations are refused. An admitted converter contributes
only to later local entries; neither its own requirements nor export routing can
use its output. The authoritative `allocated` resource values are updated in the
same transaction as the workforce routes and actual upgrade states.

An explicit shutdown or player reprioritization that displaces an online entry
sets it OFFLINE and clears its paid startup. An external resource/fuel shortfall
sets a previously paid entry LOW; recovery reuses that payment. An unpaid
configured entry remains PENDING until its startup and running requirements can
be met. Saving unchanged configuration never pays an already-paid startup twice.
Current fuel ACL membership is checked again at deposit, even after an earlier
local access check; managers can change or clear the ACL.

Fuel accounting uses integer quantities and an independent numerator of unpaid
consumption for every fuel, in FILETIME ticks per hour. For each stable segment,
`debt + elapsed_ticks * rate` determines whole consumed units and the retained
remainder. Products use a wider integer. Reads, small deposits, configuration
changes and restart do not discard this remainder. Catch-up stops at each
actual exhaustion boundary, reallocates, and continues with the resulting
rates; a lost converter cannot burn dependent fuel throughout an entire outage.
The durable scheduler holds only the next exhaustion deadline, not an hourly
poll or a per-space-tick database task.

The public fuel response has a single `last_updated` for all fuels and cannot
encode their distinct fractional phases. At one snapshot, fuel A can owe 0.9
units and fuel B 0.1 while both report their current integer amounts. A then
decrements after 0.1 unit-time, although the client predicts a whole unit-time.
Each fuel's continuous phase error is strictly less than one unit; the rounded
integer display can differ by one unit after a hidden phase crosses a boundary.
The server retains both exact debts and applies depletion/LOW at their actual
deadlines; no unknown protobuf precision field is added.

Hub neutralization settles the old segment, freezes installations, clears
configured activity and fuel access, and withdraws the old effects in the
ownership transaction. A later claim does not restore old online permission or
free startup. Campaign defeat and final self-destruction settle first, then
apply the existing shared ship-loss per-unit drop probability to installed
items and whole unspent fuel. The random stream is frozen before transaction
retry; surviving real items move into an ordinary abandoned pickup container,
while unsuccessful units are destroyed. This shared loss policy is a documented
server substitute, not a claim that the retail Hub's private probability was
recovered. At this terminal indivisible-item boundary, any remaining fractional
fuel debt consumes its last partial unit before the remaining whole units roll.
Ordinary loot rights, expiry, space publication and cold restoration apply.

Actual ONLINE entries alone produce the immutable effects snapshot. Ownership
epoch, effects revision, retained catalogue identity and durable site clocks
fence replacement and restart. Repeated toggles do not reset an existing site's
first-spawn/respawn clock. Reconnaissance's exported reader validates the current
Hub ownership epoch and returns only `(type_id, power_state)` in persistent
priority order; it exposes neither the fuel balance nor ACL.

Site loot containers are not ordinary movable cargo roots. Inventory reads and
loot removal batch-check the existing site's current system, in-space membership
and completed hack, then require the live actor root to be visible and within
surface transfer range. Unhacked, retired and remote roots do not grant access;
deposits and movement of the authored container itself are refused. Nearby
authorized viewers receive the normal post-commit inventory change notifications.

## Hub reconnaissance

Activate a fitted, online Data Analyzer or Relic Analyzer on a nearby Sovereignty
Hub to play the ordinary hacking minigame. Both analyzers use the same board
engine and player-action RPCs; the versioned sovereignty policy selects the Hub
target and board tier. Starting the game does not disclose installations.

Only a won game sends `OnSovHubHacked(sovHubID, upgrades)` to the hacker's own
connection. Each upgrade is a KeyVal with `typeID` and `powerState`, in the
Hub's persisted allocation-priority order. A legitimate Hub with no installed
upgrades produces a successful empty list. This is distinct from a missing Hub
or changed ownership epoch, which refuses completion and sends no reconnaissance
notice. The result contains neither fuel quantities nor the fuel access group.

The game retains the Hub identity and ownership epoch admitted at activation.
Losing or quitting an unfinished game reveals nothing. If terminal completion
fails, quitting retries that same terminal and original epoch; it cannot adopt
the current owner's epoch or authorize a replacement Hub. Games are transient,
so reconnect/restart does not restore an unfinished attempt.

The two source acceptance scenarios share the same analyzer and board helpers:

- `services::sovereignty::tests::integration::hub_analyzer_reconnaissance_player_flow`
  is the shorter reconnaissance/capture case. After a real paid claim it covers
  both analyzers, empty/ordered successes and loss/quit refusals. A same-alliance
  corporation transfer preserves the epoch; removing that owning member through
  the real alliance RPC then neutralizes the still-existing Hub and changes its
  epoch. A final legal core attack and Quit-after-Won retry must disclose nothing.
  A real paid reclaim followed by the committed self-destruct deadline also
  checks destroyed-target refusal, without running a command-node campaign.
- `services::sovereignty::tests::integration::hub_analyzer_reconnaissance_and_paid_campaign_player_flow`
  is the longer joint scenario. Its first paid claim is in another system, making
  the tested Hub noncapital; the attacker also has a legal noncapital ship.
  Initial and replacement claims, enemy reinforcement and every attacker-winning
  node use actual paid Entosis cycles. Installed allocation and actual actor
  modifiers precede the attack; defeat withdraws them and applies ordinary
  item/fuel loss and pickup-container rules before the fresh claim. A board
  admitted before the attack cannot disclose after the target is destroyed.

Both require `tests-services,tests-content,tests-gateway,tests-ships,tests-combat`,
a dedicated initialized database, real SDE/admitted content and a unique
`INFINITY_SKYHOOK_FIXTURE_EVIDENCE` path. Only the longer case requires an actual
initial vulnerability window. An existing active capacity orbital is an explicit
initial-world premise restored through normal recovery; neither case proves its
deployment/activation. Only the low-frequency campaign/self-destruct calendars
use captured committed deadlines; paid cycles are never accelerated. The shorter
case has a one-hour timeout, the joint case four hours; both print bounds computed
from their actual SDE capture periods and fitted module durations.

The focused regression
`services::sovereignty::tests::integration::reconnaissance::paid::paid_cycle_same_system_relocation_preserves_resident_fit`
checks relocation after a real paid renewal without waiting for a completed
claim. A same-system live hull moves through the ordered position action, keeping
its membership and resident fit rather than replacing them with a cold seed.
Cross-system fixture placement completes the source's normal logout/checkpoint
before cold admission at the destination; it never clears unsettled obligations
to make placement succeed.

Set optional `INFINITY_SOV_RECON_CAPTURE` to an output file to retain the actual
production-marshal argument tuples for the `populated` and `empty` successes.
The file uses schema `sov-hub-reconnaissance-production-capture-v1` and fixture
`real-gameplay`; independently read committed rows supply expected type/state
values. Negative cases assert absence of a notice, never fabricate a capture.
Source scenarios and capture-writing code are not evidence of a completed real
run. Actual runtime results, original-client bytecode consumption, and native
GUI/live transport coverage must be reported separately; none is implied by
the existence of these tests or by decoding a marshal tuple.


## Production and storage

Planetary resource facts come from the existing versioned resource package. Both current resource identity and policy identity retain the complete authenticated package version, including its digest. Stock is held only in `game.skyhook_reagents`, not in movable inventory rows. Production is lazy: reads and one-shot business boundaries settle elapsed whole cycles; there is no per-tick or per-cycle database producer.

Integer time phase and percentage-split phase survive reads, extraction and restarts. Secure and surplus capacity overflow fills available secure room first, then surplus room; excess beyond both capacities is discarded. Extracting secure stock does not reset the percentage phase. At a definition boundary, completed old cycles settle first. Partial pre-boundary production is converted once to an exact reduced rational unit credit: whole units are allocated using the old split and capacities, and a sub-unit remainder is frozen until another boundary can combine it into whole units. Both-full storage discards this fractional overflow too, so freeing room later cannot resurrect it. The new segment starts with zero time phase and all subsequent elapsed time uses only the current definition. Removed reagent types keep existing stocks. Rational arithmetic uses checked `i128` intermediates and checked `i64` persisted numerators/denominators; an unrepresentable fraction aborts the transaction instead of rounding or losing assets.

The frozen credit also preserves its original secured entitlement, not just total quantity. The ordinary percentage remainder and an exact rational secured-credit remainder are combined with each segment's own secured percentage before integer allocation. Changing a later segment from 100% secured to 0% cannot reclassify an earlier secured fraction; that fraction remains owed until enough actual whole production is available to represent it. Whole and fractional overflow are discarded together when both compartments are full.

Before publication, restart recovery, or serving a skyhook projection, public resource identity is brought to the current package and a definitions notice is queued after commit. Every affected row settles before the first full-system notice is constructed. The historical resource API still resolves the exact requested retained version. The original client has no percentage-carry or fractional-credit field: its next-cycle preview may differ by one unit between secure and surplus, while the server's authoritative total and carry remain conserved. Frozen earned credit does not run an old-rate clock after publication. No client or protocol rewrite is used to hide this representational limit.

Secure extraction requires current ACL membership and one of ordinary cargo or the colony-resources hold. Its one-shot actor reservation samples real distance, pilot identity and ship membership at the admission linearization point; new navigation, warp, cloak and scene-exit actions are excluded until the operation releases its token. Natural coasting continues; the ship is not stopped or granted damage immunity. The token cannot be reused by another request. SQL rechecks the actual ship/location, ACL and stock, and shared loaded-cargo settlement, hull locks, hold classification and effective capacity checks apply. Stock debit, actual item insertion and notifications share one transaction. Surplus remains exclusively theft-controlled; generic inventory custody cannot open or move the skyhook or silo as an ordinary cargo container.

Lifecycle transitions and completed reinforcement repairs checkpoint actual item conditions in the same transaction as orbital state and jobs; ordinary hits still use actor state and periodic batch snapshots. Hot endpoints hold the existing condition-checkpoint gate and a matching live combat transition through committed publication. Cold endpoints use the existing cold-loader exclusion without loading the system, so an immediate restart sees the committed HP rather than an earlier snapshot. Repairs respect the latest hit and cannot restore a dying or replaced incarnation.

Successful theft places its real pickup container outside both the parent body's and Silo's collision surfaces, using the completing link's actual sampled direction and the container's static radius. The same atomic settlement creates the container and contents while debiting surplus; it does not move a container afterward or relax ordinary inventory reachability. Normal and administrative quick links share this placement path.

## Ownership and configuration

The current Hub corporation can acquire eligible foreign-alliance skyhooks during the policy's 24-hour post-claim window. Each successfully acquired skyhook costs 200 million ISK from the corporation's master wallet and appends the ordinary wallet journal entry. Acquisition changes both physical body and silo owners, applies default orbital settings and the selected ACL, and cancels an outstanding link. Repeating acquisition does not charge for an already-owned/allied asset. Destroy is a separate free RPC and transaction using the shared physical destruction/drop path, not a hidden second stage of acquisition.

Corporation transfer requires live management authority and a real destination corporation. It changes physical ownership without transferring personal assets. Ownership operations reuse the existing rare combat-law publication fence so resident body/silo law follows the committed owner.

Reinforcement-hour preference, seven optional tax bands, minimum standing, alliance/standing admission and extraction ACL persist atomically. Changing the preferred hour does not resample an already-scheduled theft window. Planetary industry import/export is explicitly refused; its eventual economy is not implemented by these tax settings.

## Verification scenarios

Source scenarios cover real deployment and activation, paid acquisition and journal conservation, ACL extraction and hold refusals, independent destruction, corporation transfer and Hub loss through organization governance. Reagent and nonzero-capacity orbitals activate in parallel under one real activation wait; local harvest assertions use their actual static potential, not a zero-equals-zero ownership comparison. The flow uses the real authenticated GM gateway to prepare inventory, and independently registered ordinary accounts prove administrative refusal. It publishes a resource-definition version from an isolated source copy and checks the actual definitions notice. After its runtime stops, it invokes the same test executable in a fresh process with Lua disabled, restores the actual surviving asset, runs real gateway reads and retained-version checks, then returns to unconditional parent fixture cleanup. Focused integer checks cover odd splits, extraction between odd cycles, changed-rate cutover, frozen rational credit and saturated overflow. These are runnable scenarios, not a claim that they have been executed.
