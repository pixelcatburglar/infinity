# Effects

## Low-shield penetration and active-module client inputs

The fitted combat condition caches effective `shieldUniformity` (attribute 484)
at the existing fit-publication boundary, alongside hit points and resonances.
Only an explicit type attribute or instance override enables this input.
Attribute metadata alone, including the SDE default of zero, is not an explicit
entity source: an entity without either source uses uniformity one. A nonfinite
effective value also uses one; finite sourced values are clamped to `[0, 1]`.
This is not a ship/NPC/category whitelist. Skill modifiers apply to the
explicitly sourced value through the ordinary dogma evaluator.
Passive recharge returns the clamped level unchanged at zero elapsed time.
Updating uniformity at the same shield anchor therefore does not introduce
rounding drift into health or the penetration threshold.

The server selects the following damage rule. For a fitted three-layer
condition, let `U` be cached uniformity, `T = 1 - U`, and `R` the pre-hit shield
fraction, clamped to `[0, 1]`. Only a positive-capacity, positive-charge shield
with `0 < R < T` is eligible. Its bypass probability is
`p = (T - R) / T`. One uniform sample `u` in `[0, 1)` is drawn while planning;
exactly when `u < p`, the **entire hit's four-component raw damage vector**
starts at armor instead of shield. Otherwise the entire hit follows ordinary
shield-first absorption. This is a Bernoulli full-hit bypass, not a split hit:
damage is never multiplied by `p` again. Each layer applies its own current
resonances and preserves ordinary raw overdamage into the next layer.

For a base uniformity of 0.75 and the Tactical Shield Manipulation skill's
0.05-per-level modifier, levels 0 through V give thresholds 25/20/15/10/5/0 percent.
At or above the threshold, at zero shield, or with uniformity one, no bypass
sample is drawn. Flat absorption, fighter squadrons and forced-loss plans do
not use this rule. The sampled outcome is frozen in the damage plan; committing
or retrying that plan does not roll again. Armor damage observation, per-layer
contributions and loss clamps use that same planned result.
Shield-gated reinforcement targets are exempt: unreinforced mercenary dens,
active mobile depots awaiting reinforcement, and shield-vulnerable skyhooks
(including their shield-only child targets) drain shield instead of bypassing it.

The client supplies attribute 484 and the skill information. The probability
curve and full-hit Bernoulli policy above are this server's selected mechanics,
not a retail formula recovered from client code. Hits add no database query,
fit reload or extra damage-vector allocation for this policy.

Ordinary shield boosting (effect 4), ancillary shield boosting (4936), the
published shield hardener type 2281 (5230), and the local Tracking Computer
type 15284 (4559) use the shared activation/publication pipeline. The client
inputs are the real `OnGodmaShipEffect` activation/retirement tuple,
`OnModuleAttributeChanges` effective attribute deltas, and `ShipGetInfo`
snapshots. Shield repair publishes absolute remaining shield charge, not
damage taken. Damage presentation travels through the ordinary
`DoDestinyUpdate` / `OnDamageStateChange` event, whose state is
`((shieldFraction, rechargeTau, time), armorFraction, hullFraction)`.
Tracking script 29001 and the compatible published optimal-range script
change the selected bonus dimensions through the loaded charge's `otherID`;
the warp-disruption focusing script 29003 is not a range script.

The original `godma.StateManager` owns effective resonance, tracking/range and
effect-display caches. Its module-attribute consumer strips the event name and
appends `scatterAttr=0`; `clientDogmaLocation` instead unpacks the full
eight-field attribute tuple. The latter callback directly updates damage,
online and heat attributes, **not** arbitrary resonance/tracking attributes.
`michelle.Park` owns the received damage-state cache. Decoding a valid packet
does not by itself establish that any of these service caches changed.

The source capture scenarios under `client/tests/shield_active` freeze fixture
inputs, inactive values and source operands before the first topic action,
then retain actual selected-session TCP requests, replies and broadcasts for
independent native replay. They cover both shield effects (including actual
ancillary charge loading/consumption), four hardener resonances, and bare,
tracking-script and range-script Tracking Computer transitions. The existing
hardener capture also submits one controlled nonlethal fitted low-shield hit:
its pre-action oracle uses fixed raw damage and inactive armor resonances/HP,
while a test-only sample input selects bypass without changing production
randomness. The real reservation/commit and production outcome completion
publish the captured armor delta and Destiny damage state; shield stays
positive and hull stays unchanged. Planner results are separate producer-state
evidence, not the native oracle. Weapon application and the larger penetration
matrix remain separate gameplay regressions.
Native protocol validation uses the original marshal runtime and original
`KeyVal` accessors; genuine service-cache/HUD execution is a separate lane,
requiring the real initialized client services, session and graphical runtime.
These are source contracts, not a claim that the scenarios, native replay or
graphical walkthrough have been run.


## Sovereignty upgrade system sources

The committed `UpgradeEffectsSnapshot` is the only authority for active Hub
upgrades. It retains the exact immutable content version and the actual ONLINE
type IDs in priority order; configured-online and resource-production definitions
do not independently grant ship effects. `space/upgrade_effects` replaces the
whole source, fences older ownership epochs and effects revisions, and treats an
empty current snapshot as withdrawal. The normal system loader restores the
same source before admitting resident fits. No second registry or periodic fit
reload is used.

Stability modifiers enter the ordinary dogma evaluator as a permanent immutable
source, separate from timed dbuff pulses. Existing hulls receive the ordinary
fit-publication receipt: condition, capacitor, targeting and motion are rebased
and owner attribute changes are emitted together. Arrivals receive the current
source at combat admission; committed fitting changes retain it. Admission to a
different system replaces, rather than carries, the previous system source.
The external-input revision also fences cold readers prepared before a source
change, including warp preparation.

| Family | Actual consumer |
| --- | --- |
| Electric | `rechargeRate` ×0.8 through the effective capacitor recharge curve; maximum targeting and directional-scan ranges +25%, including `scanMgr.ConeScan`'s effective `maxDirectionalScanRange` cap |
| Exotic | Target-lock scan resolution +25%; ordinary final fitted warp speed +2 AU/s, normalized through the live evaluated base warp speed after other modifiers |
| Gamma | Resident shield capacity +5%, local and ancillary shield-booster amount +5%, and shared capacitor capacity +10% |
| Plasma | Resident armor capacity +5%, local and ancillary armor-repair amount +5%, and actual running overload benefits +10% |

Local repair selection uses the module's real SDE repair effects, not its name
or a generic module-wide bonus; remote repairers are not local repairers.
Overheat improvements scale each running overload modifier around that dogma
operation's neutral operand. For example, a ten-percent improvement to a
fifty-percent overload bonus produces a fifty-five-percent bonus, not a
ten-percent multiplication of the final fitted value. It does not reduce rack
damage or grant overload benefits while the module is not overloaded.

Source compilation and publication run only on committed changes. Ship access,
cycles, shots, NPC decisions and destiny ticks add zero SQL and zero Lua calls;
the evaluator shares one `Arc` of source operands per system. Health, charges,
heat and cargo retain their existing actor/checkpoint ownership.

Site lifecycles are separate low-frequency work: regular clocks commit with
allocation, while the shared `sov-upgrade.sites` jobs perform durable SQL for
generation and per-site deadlines. Their database work is not a ship, NPC or
actor-cycle hot path. A regular replacement is due at the later of actual clear
time and previous spawn time plus its typed content interval.

An actual eligible clear can produce a separate five-percent auxiliary site.
It has its own durable lifetime job, no ordinary slot binding and no escalation
chain, even when the selected Large layout ID is unchanged. Earned or partially
earned container scenes retain their existing loot/linger lifetime across source
withdrawal and ownership loss. A job's `completed` marker denotes detached
cleanup, not a success decision or reward. Completed scanner entries are hidden
in memory; restart restores their exact site jobs and preserves physical loot.

Cynosural Navigation, Cynosural Suppression, Advanced Logistics and Supercapital
Construction retain real installation, resource allocation, startup and ongoing
fuel obligations. Their corresponding player facilities remain unsupported:
the upgrade alone does not create a beacon, jammer, bridge or construction
facility, and does not change NPC-station industry permissions.

Focused source scenarios cover resident defense publication, entry, committed
refit, departure, cold source recovery, stale-owner withdrawal, effective
scanner visibility, capacitor capacity and real overload selection. Synthetic
source fixtures exercise the engine boundary, not the installation economy or
retail content balance. Native rendering and graphical client walkthroughs
are separate verification boundaries.

## Ship cynosural fields

Published ordinary, covert and industrial ship generators use the existing
activation, fitting, skill, online, capacitor, resident-fuel and cycle owners.
They refuse high-security space and speeds above the effective
`maxVelocityActivationLimit` when `maxVelocityLimited` is set. Duration,
spawn radius and speed/warp/cloak modifiers are effective dogma values.
Docking additionally honors the running generator's `disallowDocking`.
`disallowEarlyDeactivation` preserves the paid field until its cycle ends.

Each accepted generation owns one physical field ball of its matching SDE
type, with source ship/module/character slim identity. Scene birth/removal
loads and retires the native type model. The shipped `cynosuralGeneration`
effect has an empty GUID: no invented `OnSpecialFX` name is sent. An actual
nonempty GUID still uses the shared Current-effect publisher.

The existing Fleet holds a character-keyed module beacon view and sends
`OnFleetJumpBeaconModuleChange(character, system, field, type, active)`.
Initial membership, joining and reconnecting replay the real notifications
after the fleet session change; extra `GetInitState` fields are not used.
The native JumpBeacon broadcast checks the sender's own live view as well
as the existing hierarchy and scene rules.

Field lifetime belongs to the running activation, not a second registry or
timer. Normal retirement, forced offline, fitting removal, hull departure
and loss remove discovery and the physical field through the shared
generation-fenced terminal. Discovery retirement also works when no actor
remains for scene publication. Fuel debits remain resident until the ordinary
30-second checkpoint or manual/departure/loss settlement; no cycle SQL or
immediate actor-state persistence is added.

Fleets and module activations are process-local. Disconnect reserves a seat
but is not live membership; reconnect accepts that reservation. Explicit
leave or reservation expiry removes the seat, and an empty fleet is deleted.
Leaving clears that character's beacon view without cancelling the paid
physical field; joining another fleet cannot inherit it. Restart restores
neither running fields nor numeric fleet authority.

Active mobile inhibitors reject new ordinary and industrial source admission
in their local scene and SDE center radius. Covert sources are exempt; existing
paid fields are not stopped retroactively. Suppression reads actor memory and
adds no SQL to activation cycles or movement. Per-pilot jammer notifications
follow actual coverage, not a system-wide flag.

Direct jump travel consumes the real Running field and active mobile deployment
through current fleet discovery. The same hull checkpoint owns fuel, capacitor,
fatigue/cooldown and movement; arrival restores post-spend cargo. Tethering,
incursion suppression, sovereignty-system jammers and dungeon restriction
producers remain separate work. See [limitations](limitations.md).
Arrivals draw one uniform-in-volume point inside the source's effective
`cynosuralFieldSpawnRadius`; an ordinary/covert mobile source without a positive
static radius uses the five-kilometre cynosural arrival rule. The endpoint is
chosen before the travel transaction and is never rerolled by its retries.
Direct-jump fuel is the effective units-per-light-year product, normalized to
six decimal places and then floored to whole units. A zero-unit bill spends
nothing; module-cycle fuel retains its separate round-up rule.

## Fleet ship jump bridges

Ordinary, covert and industrial ship portals open through the existing module
activation, capacitor, cycle-fuel and effect owners. Fleet discovery begins
only after the activation is accepted. The paid window ends at its normal
cycle boundary; forced offline, source departure or loss retires it through
the same activation generation. No second bridge timer runs.

Fleet discovery sends `OnBridgeModeChange(ship, destinationSystem, field, active)`.
Joining members receive current bridges after their fleet session change.
Leaving or disconnecting revokes the source seat and explicitly withdraws
its bridge; a later membership cannot inherit an old window. Discovery alone
never authorizes travel: the actual portal, source ship and original beacon
generation or deployment must still be current.

A passenger must be another live member of the same fleet, in the source
scene and within 2500 metres of the provider's hull surface. The portal's
effective passenger-attribute selector controls eligibility, including the
ordinary attribute's default of one. A passenger needs no jump drive.

The provider pays whole fuel units rounded up from distance, passenger mass,
portal mass factor and provider consumption, plus the portal's extra amount.
Positive effective mass factors take precedence; the three published portals
retain their client factors when the static export has rounded them to zero.
This billing is separate from opening the module and from direct-jump billing.
Passenger fatigue combines its own multiplier with the provider's bridge
multiplier; the stationary provider acquires no passenger jump timer.

Both ships checkpoint pending quantities in the travel transaction. That
transaction spends provider fuel, writes passenger timers and moves only the
passenger. Each hull receives its own post-commit cargo view. A refusal leaves
both ships and their fuel in place. The original caller owns the passenger's
session change and arrival; there is no substitute client.

## Conduit group jumps

An anchor with a positive fitted hull passenger selector and jump capability,
including a carrier, uses the hull's selector, group size and fuel consumption
without requiring a bridge module. When the hull selector is zero, black-ops
and industrial anchors use the fitted online portal's effective passenger
selector, group size and fuel consumption. Passenger eligibility uses the
evaluated attribute named by that selector, not a static hull-group fallback;
the carrier selector 5682 has an SDE default of one and explicit zero exclusions.
Candidates must be live fleet members who accept Conduit jumps and satisfy the
current hull, movement, cooldown and local-space rules within 10000 metres of
the anchor's surface.
Eligible characters are selected in character-ID order up to the passenger
limit; the anchor does not occupy a passenger slot. An empty eligible set
permits an anchor-only jump. After selection, a refusal rejects the whole
selected group: no passenger is silently removed or replaced.

Each selected passenger's original connection must consume the request and
confirm its current session before any game locks are acquired. That owner
keeps the real client until the common travel result. A busy or changed owner
refuses preparation, rather than queuing another request or constructing a
substitute client.

One transaction checkpoints every travelling hull, pays only the anchor,
persists every character's jump deadlines and moves the whole group. Group
fuel truncates the distance-times-consumption product to whole units; it does
not use bridge rounding. Each character uses its own fatigue multiplier.
Destination capacity and per-member arrival state are reserved for the whole
group before the transaction. Existing destination combat work involving a
selected character must finish first; unrelated combat continues normally.
Aborting preparation leaves qualification history unchanged. The source removes
the group in one actor turn and the destination installs it in one actor turn,
with a controlled handoff between the two actors.

Once the owned settlement has accepted the group, caller cancellation or a
socket failure cannot refund the fuel or return one member to the old scene.
Each original connection applies the committed destination before its normal
cleanup. Anchor and passenger notifications use `OnGroupJumpAnchorActivated`
and `OnGroupJumpedPassenger`; those notices do not authorize the transfer.

## Superweapon visual effects

Titan superweapon presentation uses the client-exported GUID families:
`effects.SuperWeapon{Amarr,Caldari,Gallente,Minmatar}` is consumed by
`SuperWeapon`, `effects.SWDamageBeam{race}` and `effects.SWSlashBeam{race}` by
`DirectionalWeapon` and `SlashWeapon`, and `effects.SuperWeaponCone` by
`DirectionalWeapon`. The shared constructors in
`space/system/super_weapons.rs` preserve these identities for gameplay and GM
previews.

Directional effects receive a `util.KeyVal` `graphicInfo` object with
`targetOffset` and `duration` fields. Slash effects receive the same object
shape with `startTargetOffset`, `endTargetOffset` and `duration`; duration is
milliseconds and offsets are three-component vectors. The field names and
object shape are part of the client wire contract.

Positional activation RPCs use the shared lifecycle admission and actor runtime.
Single-point and slash requests validate the fitted module and targeting mode
before activation. Hit geometry limitations are documented in [Known limitations](limitations.md).

### Disruptive lances

Published modules carrying `debuffLance` (11691) are classified from loaded
SDE independently of the authored titan catalogue. They accept the same
single-point RPC and shared one-shot activation, fuel, capacitor, warning,
area-neutralization and cylinder-pulse pipeline. Fitted canFitShipType/Group
restrictions still apply; `activationRequiresActiveSiegeModule` requires an
online, active module owned by a genuinely Running siege cycle, rechecked
before payment. A fitted module with `disruptionLanceDisallowCloaking` refuses
cloak activation even before it fires. Security admission follows the module's
effective dogma flags: disruptive lances do not inherit titan low-security or
capacitor exemptions.
In low-security empire space the delayed area shot still requires the pilot's
safety to be disabled before capacitor or fuel is spent. Its registered
positional catalogue supplies the validated fitted `maxRange` contract when
the dogma effect omits a range column; unknown effects receive no fallback.
The warmup neutralizer's selected incoming-resonance attribute is applied as
a remaining multiplier: one means full application, zero means immunity.
An absent selector leaves the amount unmodified.

The client `SuperWeapon` consumer uses
`effects.SuperWeaponLance{Amarr,Caldari,Gallente,Minmatar}` with a real transient
Modular Effect Beacon as its target, not directional `graphicInfo`. The
scene-only beacon uses the module's otherwise unused ball identity; ordinary
scene add/remove actions publish it and a ball-token-fenced timer removes it.
It never becomes a persistent item or a combat target.

Every live ship caught by a pulse receives timed native dbuff collections
4 (warp penalty), 6 (jump/dock denial), and 2201 (incoming repair impedance),
even when damage application is zero. Duration comes from fitted
`doomsdayAppliedDBuffDuration`; the shared actor skyline and expiry timers
refresh the latest deadline without multiplying repeated hits. The repair
operand is −50 percent, from CCP's published *New Lancer Dreadnoughts* policy.
Warp admission, queued warp and warp-capacitor commit use the resident scramble
attribute; docking checks the resident docking denial at admission and commit;
ordinary gate/wormhole transfers recheck drive-jump denial before the condition
transition. Remote repairs consume target impedance through the shared repair
authority, exactly once even when their dogma selector already names it.
Sublight movement remains available. Direct jump drives enforce the shared
drive-jump denial; tethering remains an unimplemented consumer.

Pulses and expiration do no database work. Target state lives only in the
existing actor runtime inputs and resident fit; capacitor and health retain the
shared snapshot authority. Restart or scene departure drops these transient
inputs. Native client rendering has not been runtime-verified.


## Ordinary Abyss room effects

Ordinary Abyss rooms reuse the shared NPC combat, projectiles, resident dogma,
DBuff and condition owners. Weather, clouds, towers and suppressors use their
resolved SDE attributes and effect metadata. Environment sampling is actor-local:
it does not query SQL or invoke Lua on each tick.

A run retains its compiled content identity and sampled three-room plan.
The 24 NPC families, 15 layouts, budgets, geometry and economic quantities are
server-authored content, not recovered retail-private probabilities. Required
NPC completion follows the accepted ordinary death record, never a despawn.

Room departure removes its environment inputs before the shared transfer
publishes the arriving ship. Boundary damage uses normal resistances and the
same death settlement as combat; equality with the run deadline is failure.
Terminal room reclamation retires actor deployables and cancels their lifecycle,
expiry and terminal jobs before deleting their lifecycle and physical roots in
the lease-release transaction. It does not fabricate ordinary Scoop receipts.

An offline live ship keeps its resident condition and can still take damage.
Restart evacuates durable survivors instead of restoring combat waves. Native
rendering and end-to-end client UI coverage remain subject to the global
verification boundary in [limitations](limitations.md).

## Interdiction, ordinary components and mining clouds

These source contracts do not establish executed server tests, native protocol
compatibility or rendered effects.

The unscripted `warpDisruptSphere` Python effect is the authority for its
three ship penalties and two propulsion-group modifiers. The latter apply
post-percent changes to group 46's `speedBoostFactor` (567, operand 1270) and
`speedFactor` (20, operand 1164). The static effect export has no
`modifierInfo` for effect 3380; these are recovered Python-effect semantics,
not invented static rows. A loaded focused script must not enable these five
unscripted penalties.

Burst Jammers and Higgs Anchor rigs carry passive
`higgsWarpBubbleImmuneRemoval` (6660). Its post-assignment of
`warpBubbleImmune` from `warpBubbleImmuneModifier` follows the nullifier's
pre-assignment and subsystem additions. This is a fitted passive counter,
including an offline fitted Burst Jammer, not an invented mutual activation
refusal. Hazard and corruption system exceptions still require real system
state producers.

Ordered actor processing also considers ships already in warp. It retains the
existing destination-local 500 km catch geometry, re-evaluates current immunity
and refuses candidates behind the ship or beyond either braking window.
Retargeting changes cruise length and endpoint, not the original acceleration,
peak speed or effect stamp; it adds no second warp-capacitor payment and does
not teleport a landed ship back into a field.

Mobile micro-jump units, scan inhibitors and observatories extend the existing
deployment lifecycle, rather than acquiring a second inventory or deadline
authority. Their operands come from startup-loaded space components. Published
profiles for these three families have no Scoop component. Their running
spools and cloak state are transient; durable deployment identity and expiry
remain with the shared lifecycle.

The micro-jump component publishes `component_microJumpDriver` as a FILETIME
start or `None`. The original client derives its visual end from this value
and `spoolUpDurationMillisec`; the timestamp is not a cooldown deadline.
Admission and completion use the actual unit, range, ship membership, effective
mass and scramble/movement state. Completion reuses the normal micro-jump
movement path and 100 km client distance. No component cooldown is invented.

Scan inhibition is an actor-memory query over active, unexpired physical
blockers and sampled positions. It hides ships and deployables in range from
directional and combat-probe results, but never hides a scan inhibitor itself,
even inside another inhibitor's field. A lifecycle terminal withdraws coverage.

Observatory pulses use the component interval and probability, with
generation-fenced actor timers. Module cloaks have a fifteen-minute stable
window under the current server policy; gate cloaks are not candidates.
Recloaking establishes a new start. A successful pulse uses the existing
module-cloak stop path. Cold restoration keeps deployment cadence without
replaying missed pulses; cloak starts and active module cloaks are not restored
from persistence.

Mining cloud preparation reads the asteroid's positive `damageCloudChance`
and `damageCloudType`, then evaluates the character-domain suppression
modifiers against that asteroid probability in the resident evaluator. It does
not multiply the character attribute's default zero. Deep Core Mining's real
5372/5373 effects supply suppression. The current static export supplies no
522/543/546 or 5372/5373 crystal rows, so no crystal-only reduction is invented.
The referenced cloud type supplies radius and all four damage components.
After successful extraction, one actor-local sample can deliver one shared
area-damage pulse with canonical combat facts and loss settlement. This does
not model a lingering cloud entity, repeated cloud damage or a recovered
retail-private cloud lifetime. Cloud handling adds no recurring SQL reads or
immediate persistence of actor-owned ship state.

## Architecture and activation

The single registry in `crates/space-sim/src/services/effects/registry.rs` resolves an
SDE effect ID to a behaviour kind and a descriptor carrying the effect's SDE
metadata, including its GUID, category, timing and range attribute IDs, and
behaviour flags. Explicit behaviour classifications and exclusions take
precedence over the generic modifier fallback. Effect names may be used to find
SDE data, but do not select runtime behaviour.

Activation checks that the item belongs to the pilot, is fitted to the active
ship, and is online where required. The shared validation applies at the
activation trust boundary; the online RPC and activation of the online effect
use one online operation. Scope is checked against the item's type and group:
explicitly excluded groups are denied, rather than admitting only a client-side
allowlist. A recognised kind is not necessarily an implemented behaviour.
Unsupported or out-of-scope activations are visibly refused, including those
with modifier data; they are never treated as a generic animation.
The same boundary runs the shared security-class check. A module carrying
`disallowInHighSec` refuses in high-security space; a module carrying
`disallowInEmpireSpace` (Bomb Launcher I/II, Defender Launcher I and the
warp disruption field generator) refuses in every positive-security
(empire) system, low-security included, with `CantInEmpireSpace`.

The Pulse Activated Nexus Invulnerability Core (PANIC) applies its protection
and action restrictions to the activating ship and eligible fleet ships in
range. The restrictions expire with the pulse. New attack attempts use the
ship's current effects; a missile already in flight keeps its original payload
even if the launcher stops and reloads before impact.

The industrial-invulnerability content dataset is published with the existing
`adaption-content` tool, using `--panic-source <client-source-root>`,
`--client-build <build>`, and `--output <existing-output-root>`; add
`--publish` to switch that output's current pointer. The source root must contain
`dbuff/common/industrialInvulnConst.py` and `dbuff/const.py` from the same client
build. The tool reads literals without executing Python and records both source
hashes and lengths. Collection 58 is captured as -101 and published at the
approved -100 revision. The operator is responsible for matching the build.

Unsupported attempts are logged and recorded once per effect name and type ID
per process. A GM with the existing slash role can use `/effects unsupported`
to list recorded pairs. The process-local list resets on restart and is not an
inventory of every unsupported SDE effect.

Recurring work (cycle repeats, drone phases, shots) is meant to run from the
system actor's state without a database round trip. `AGENT.md` (Recurring work
in space) states the rule; `docs/limitations.md` lists the paths that still
load or write on every repetition. A resident loaded charge pays exactly one
signed 64-bit unit in the actor, marks that absolute dirty and publishes the
existing quantity notice. One finite permit, bound to the slot's incarnation
and type, admits only work that may still pay. The captured charge token
carries the membership and must name the same ship, module and type before
payment; success, refusal, cancellation, stop and drop release the permit
without waiting out a cycle timer or a missile already in flight. The same
actor turn removes an emptied charge node.
Pending means a reload reservation still owns the slot; unknown means the
durable outcome was not established. Either refuses a new payment, and unknown
stays unusable until a fresh read reseeds it.

Dirty loaded quantities join the position snapshot under its gate. One absolute
batch updates positive ship, flag and type rows and deletes zero rows; it never
inserts. Only a matched row whose identity and quantity still equal the capture
is cleared, so a shot during the write stays dirty. An unknown snapshot result
stays dirty for the next period. A charge-changing business or boundary
transaction first waits out admitted permits, then settles that absolute before
its own decision. Known commit publishes the new absolute and pending flag;
known rollback keeps the previous absolute and dirty bit; unknown invalidates
the quantity and reseeds the durable charge, pending reservation and module.
A failed fresh read stays held and unknown, and none of these paths replays
cargo creation, a refund or a probe launch. The default period is 30 seconds.
After three consecutive unfinished loaded periods, or during shutdown drain,
only new loaded use pauses. A crash or an older fresh value can drop unsaved
consumption. Not every effect avoids SQL, and loaded charges are not zero-loss.

## Fitting and online resources

The shared fitting policy validates inventory moves and online transitions with
the same Fit evaluator. Fitting checks structural constraints, including rack
and slot availability, hardpoints, calibration, hull restrictions, fitted
group and type limits, and skill prerequisites. CPU and power shortages do not
prevent an offline fit: they refuse the online transition, using effective
output and load with the prospective module online. Numeric client-side fitting
warnings without corresponding UserErrors use the server's existing
`CustomNotify` fallback.

The online mutation core owns the database transition, weapon-bank changes and
the outbox for effect and attribute notifications. Legal ship priming makes no
online-state changes. Priming and boarding reconcile legacy overfits; GM dogma
overrides and skill losses also reconcile affected hulls. The cascade compares
the CPU and power load/output ratios, chooses the worse resource, and offlines
its largest contributing ordinary module before service modules, breaking
remaining ties by item ID. It reloads the effective fit after each offline so
lost online bonuses can cause further changes. Notifications and bank stops
are dispatched only after commit.

Fitting operations publish one final effective-attribute batch per affected hull
after inventory changes. In space the system actor merges committed fitting
fields into its current fit and rebases current condition and capacitor without
discarding live changes. For stored hulls the transaction samples condition
before fitting and rebases it against the final fit; shield capacity or
recharge-rate changes checkpoint the rebased condition in the same transaction.
Capacity changes precede their current charge or damage values in the batch.
Recharge-rate changes also publish the sampled current charge. Fitted motion is
evaluated from the current actor fit and queued for the next destiny boundary;
membership, live phase and projection revision fence the queued action.

Committed writes outside inventory changes publish precise field deltas
instead of reloading a fit into the actor. A GM dogma override on a hull or a
fitted module captures its before-fit inside the transaction before the write,
so the published delta is exactly the committed change; a real owner's drone
receives only its own override on its live instance. Overheat damage changes the
resident module field immediately; burnout also offlines the module, stops its
activation or weapon bank and publishes effective fitting changes through the
same actor receipts. The real owner, never a delegated controller, receives the
attribute notifications. Durable module condition follows the ship checkpoint.

In space, a module's real active-flag transition publishes the changed
effective attributes to the piloted ship's owner on
`OnModuleAttributeChanges`. The resident fit is compared before and after
the flag change over the same candidate set the fitting publisher uses:
ship values key to the ship, module values to their own items,
capacity rows carry their current charge or damage pair, and a
recharge-only change republishes the stored charge. A normal activation
or cycle stop sends `OnGodmaShipEffect` before the attribute batch; an
immediate forced stop may publish the batch before a later stop effect or
none at all. A repeated same-state write publishes nothing, and a ship
without a reachable pilot skips only the publication while the flag
change, drone propagation and output rebase still run. Each emitted row
also records a DEBUG event carrying the source module, affected item,
attribute and both values for deployed verification.

`ShipGetInfo` includes effective attributes introduced by fitting modifiers,
including runtime collections, even when absent from the type values and
item overrides. Live capacitor, damage, heat, disintegrator ramps and
adaptive armor readouts retain their authority over the snapshot.

In space the same before/final emitter publishes the piloted ship's
effective attributes on `OnModuleAttributeChanges`, keyed to the ship and
its fitted modules, when other actor mutations change them: projection
apply, operand change, identity replacement, removal and expiry (a source
module moved to a new target publishes on each); character input
replacement and deadline expiry of skills, implants, boosters and expert
systems; and overload on and off. Old values are captured before any
expiry runs, the mutation applies once, and a combined expiry and mutation
emits one batch rather than two, pairing capacity rows with their rebased
charge and republishing the stored charge on recharge-only changes. A
renewal or same-state write that changes no value sends nothing, and a
ship without a reachable pilot updates actor outputs without building
notification rows. Existing effect, heat, EWAR and brain notifications
keep their order and payloads. Each resident owned drone publishes
through the same emitter and before/final receipt to its real owner,
never a delegated controller: rows key to the drone's own `Key::Drone`
item and pair its own condition, charge and capacitor values. One
receipt per drone covers owner-ship input propagation, direct character
inputs and the ship publication's owned-drone fanout, cold
owner-package handoff, direct drone projections and the copied
owner-ship projection domain, and real deadline expiry, keeping the
call-local dedup, capacity pairing and same-value silence. A ship batch
never carries a resident drone's rows, and a drone batch never carries
copied owner-ship keys. Abandoning a drone publishes its old-to-final
own attributes to the former owner in the actor turn before the state
and activity notifications that make the client unload it; bay and
stored priming stay on the existing cold paths. A drone without a
reachable owner, and NPC or type-only records, update actor outputs
without publishing.

Skill, implant, booster and expert-system changes publish the complete
character domain through the same committed outbox to every live recipient the
pre-transaction fences captured: a piloted hull and that owner's drones in any
system. The publish happens even with no online or fitted module at all; an
actor record that no longer matches owner, generation or live phase is skipped
rather than reloaded. Real booster and expert-system deadlines are then expired
by the actor's own deadline gate, not by republishing or a TTL reload.

Charge completion counts the charge currently loaded under the existing
completion lock plus only reservations that still exist. A magazine emptied
while waiting is a cold insertion: it primes the complete sublocation and
publishes fitted topology. A positive same-type refill publishes only a
quantity delta from that current amount. A different charge type, or a module
that is no longer the original module at the same ship and fitting slot for
the reservation owner, rolls the whole completion back and keeps the
reservations. Actual cold charge insertions and removals use the same
before/final fitting boundary, without online-resource reconciliation. A type
switch that completes removes the old key before the new key is primed;
unloading publishes its zero quantity. Shot and ordinary
quantity consumption do not load or publish a new fit. Client verification of
these charge notifications and modifier transitions remains outstanding.

A turret whose type declares no charge group or size fires without a loaded
charge: activation skips the loaded-charge guard, each cycle reads raw damage
from the module's own effective damage attributes times its effective
multiplier, and no charge transaction, quantity change or reload runs. The
activation carries no charge sublocation. Charged turrets, launchers and every
other weapon family keep the existing admission, consumption, reload and bank
behaviour; modules whose active effect is not a turret are unaffected.

## Behaviour status

| Kind or family | Status |
|---|---|
| Turret, missile, local shield/armour/hull repair, propulsion, mining | Existing behaviour uses the shared lifecycle. |
| XL torpedo, XL cruise and rapid torpedo launchers | Use the shared missile, reload and overheat lifecycle with fitted skills, charge compatibility and target admission. An accepted launch spends one resident charge and its paid projectile survives a manual source stop; module heat damage and remaining ammunition join the ordinary checkpoint. |
| Capacitor boosters, neutralizers, nosferatu, capacitor transfer and fueled local repair | Supported through the shared lifecycle. Charged ancillary shield boosters bypass capacitor discharge without an amount multiplier; fueled ancillary armor repair pays normal capacitor and uses its fitted charge multiplier. Uncharged ancillary repairs use their normal capacitor cost and base amount. |
| Modifier-only and online effects | Supported through the modifier and online paths, subject to validation and scope. |
| Hacking and probe launch | Classified for existing exploration paths; classification alone does not guarantee every item or call path. |
| Projected web, warp disruption and scrambling, target painting, sensor damping, tracking and guidance disruption, remote sensor and tracking enhancement | Runtime projections use the shared Fit evaluator and actor-owned lifetimes. An accepted projected cycle starts its sustained Current FX, keeps it while the projection is held, and retires it on projection retirement. Warp scramble status refuses warp entry; a scram that blocks propulsion stops a running microwarpdrive and refuses a new activation, without stopping afterburners. A warp disruption field generator still presents `warpDisruptSphere` to the client while a loaded focused script runs its own projected scram or disruption effect, captured once from the module without re-applying the script's own rows; when the script's discharge attribute is absent from the module the cost falls back to its capacitor need, 60 GJ per six-second cycle on an unbonused WDFG I before fitted modifiers. The module's `disallowAssistance` attribute blocks incoming remote assistance while the scripted activation runs, the same restriction as on the unscripted generator. |
| Warp disruption field generator (unscripted sphere) | Activating `warpDisruptSphere` without a loaded script raises a ship-sourced warp-disruption field at the fitted effect-range radius (attribute 103): a ship intersecting the field cannot enter warp, a ship still aligning when the field rises is cancelled, and a warp activation whose entry point lies within 500 km of its original destination lands at that entry point instead. A positive fitted or innate `warpBubbleImmune` passes. The field follows the source's sampled position, retires with the activation or when the source leaves the scene, is transient actor state and publishes the SDE field animation with `graphicInfo.range`. The generator's mass, max-velocity and signature-radius penalties apply while it runs. While the generator is active its `disallowAssistance` attribute refuses incoming remote assistance onto the source ship (remote repairs, capacitor injections and assistance-flagged projections are refused) and assistance projections already present drop when the first cycle publishes the module's active bit, resuming when the generator retires. |
| Remote shield, armor and hull repair | Locked ships and NPCs use fitted amounts and range/falloff, rechecked at application. Server policy applies shield at cycle start and armor and hull at cycle end. Ancillary variants use the same charge, reload and capacitor rules as local ancillary repairs. Mutadaptive remote armor repair applies its current fitted ramp bonus and advances only after an accepted repair, including a valid full-health repair. Its bonus resets on a new activation, target or target incarnation and is capped by the effective fitted maximum. Accepted player assistance inherits the helper's remaining weapons, PvP, NPC and legality timers. |
| ECM and burst jammers | Targeted and area jamming use the shared lifecycle, fitted sensor strengths and actor-owned jam lifetimes. |
| NPC remote shield, armor and hull repair | NPCs assist the most damaged eligible ally in their spawn group or ownership set, using fitted SDE repair amounts. |
| Smartbombs, bombs and Vorton weapons | Area pulses, delayed bomb impacts and chained Vorton hits use the shared lifecycle and damage paths. Vorton hits apply the shared missile application per target; no tracking or hit roll is involved. In-range missiles and bombs also take the pulse's base damage after source admission, with no friendly filter; a destroyed bomb does not detonate. |
| Cloak, micro jump drive and compression | Actor-owned cloak visibility, queued micro jump movement and fitted compression availability use the shared lifecycle. Micro jump range uses fitted dogma when the module type has a range row; otherwise it uses the client 100 km distance. Invalid fitted ranges are rejected. A positive fitted `activationRequiresActiveIndustrialCore` admits the facility only while the same ship has a genuinely running industrial or compact core; a missing or zero requirement keeps the previous admission. Retiring the last such core withdraws that facility. |
| Micro jump field generators | Ordinary and capital generators share one spool, source-first SetBallPosition commands, signature bloom cleanup and the tracked fitted reactivation delay. Fitted range and radius select piloted passengers; the source consumes no passenger slot, and surplus candidates are sampled without replacement. The capital generator has independent ordinary and capital budgets (`mjdShipJumpCap`, `mjdCapitalShipJumpCap`); `isCapitalSize` and the Industrial Command Ship group identify capital-budget hulls. Legitimate siege passengers can move without lifting any other mode lock or ignoring hostile scram. All moved ships keep their own velocity and heading and receive the same displacement. Only successfully moved ships receive the fitted post-jump warp and micro-jump restriction, through native timed dbuffs and actor expiry. A rejected or cancelled source leaves every passenger behind. |
| Salvage, tractor, cargo, ship and survey scanners, automatic and passive targeting | Supported through their shared lifecycle families. Survey results come from the separately triggered modern `miningScanMgr.perform_scan` RPC, not a pushed module result. |
| Precursor disintegrator spool | Supported for fitted players, banks and NPCs through the shared lifecycle and one pure ramp: base at bind, fitted per-cycle step, fitted cap, reset on a replaced incarnation. A bound NPC shot that cannot fire, target loss and a damage-free resident fit each end the ramp and its beam. |
| Interdiction sphere launcher | Activating `useMissiles` on a bubble-probe launcher (group 589) runs the probe-launch family while notifications keep the presented effect. One loaded compatible charge is consumed and one stationary damageable probe is born. Warp probes raise a field on their own ball for their dogma lifetime; a stasis probe fires one delayed pulse and then removes itself. Scanning `probeLaunching` stays on the exploration path. |
| Ordinary festival launcher | A published group-501 Festival Launcher or Display Launcher activates through the existing `dogmaIM.Activate` `useMissiles` request. Before aggression the actor admits the full resident charge token: a published group-500 charge whose default effect is snowBallLaunching and whose metadata is neither offensive nor assistance. The resolved effect stays 101 and missile-kind, with that admission attached; notifications and the nonoffensive animation keep effect 101. Each accepted repeat pays one loaded unit and inserts one native projectile in the same actor turn. Contact, expiry, invalidation and area destruction use the existing flight terminal; the finish callback does no gameplay work. There is no combat attempt, damage, repair, retaliation, Crimewatch, hit or miss. A reload, unload or different charge identity ends the old activation. The last unit removes that charge node and the next repeat stops. The launcher is a singleton, so a resolved bank with another member is refused. Direct snowBallLaunching, structure launchers, unpublished types and melted charges stay refused. |
| Command bursts (armor, shield, skirmish, information, mining) | Shared lifecycle, charge-sensitive: each cycle consumes one charge and lands the module's effective warfareBuff collections on the source ship and on every fleet member's ship within surface range as timed runtime modifier sources; per-source skylines with strict expiry, SDE Maximum/Minimum fold through the shared evaluator for every collection alike; `OnDbuffUpdated`/`OnFleetBoosted`; transient `WarfareLinkSphere*`/`WarfareLink*` FX; landed buffs are not revoked when the source leaves; directional scan range (2465) and hacking virus coherence (2468) are read from the resident fit by ConeScan and hacking start, and analyzer/salvager range and salvager duration (2465/2481) reach those modules through the fit; probe strength and deviation collections 2464/2466 are consumed through the resident fit by the shared dogma evaluator, and probe scanning applies no extra multiplier. |
| Titan Phenomena Generators | Uncharged command-burst family for effect 6753. Each successful cycle pays fitted capacitor and isotope fuel through the shared owners, then lands four effective warfare-buff collections on eligible ships in fitted surface range, without a fleet snapshot. NPC ship fits bind to their concrete actor identity so the same evaluator applies real attribute changes. Pulses resample recipients; leaving range or source departure does not revoke earlier buffs. Shared dbuff aggregation, deadlines, notifications and weapons timers apply. The reference `effects.TitanEffectGenerator` GUID is emitted without a substitute; native visual resolution is unverified. |
| Adaptive armor hardener | A running `adaptiveArmorHardener` adapts at the end of each paid cycle, never at the midpoint. The tally is armor hit points that got through the ship's resistances and were clipped by the armor still remaining; shield-only, hull-only, resistance-free flat damage, a refused or replayed hit, and a hit that would destroy the ship do not enter it. The two least-damaged channels, and every channel that took no armor damage, each give up to the module's fitted shift; the damaged channels share that amount equally. A cycle whose tally is empty keeps the current profile. The profile is ephemeral: a manual stop's last paid cycle still adapts, then stop, offlining, refit, a replaced module, a new ship membership and a stargate jump return the fitted baseline, and nothing is stored. The module tooltip and the ship armor rows use the same profile. The shipped client effect only declares the four armor-resonance operands, so this redistribution is the server's own; public developer material describes the same end-of-cycle idea with different arithmetic, and this server does not copy either. No client walkthrough was run for sustained single-type damage, an unbroken shield, an empty cycle, cycle-end module and ship values, or a stop, restart and stargate jump. Passing the server tests does not show that the client displays those values. |
| Clone vat bay and Tactical Capsuleer Recloner | Accepted `cloneJumpAccepting` and `cloneRespawnBay` activations publish actor-owned fleet facilities under their activation generation through the shared lifecycle. The recloner's finite candidate selection, per-attempt decision seal and fuel spend run inside the original capsule-loss transaction; its durable arrival receipt protects the respawned capsule until the original absolute deadline and is consumed exactly once by the first accepted changed navigation or warp, or a new manual lock. |
| Explicitly excluded capital, structure and other out-of-scope groups | The remaining excluded capital and structure effects are refused even when an effect has modifiers. Published siege, ordinary and Stellian triage, and the industrial and compact cores are admitted as ship modes. |

## Duration-bounded activations

Pure-modifier consumers run a bounded activation instead of a repeating
cycle: the assault damage control (`moduleBonusAssaultDamageControl`), the
emergency hull energizer (`emergencyHullEnergizer`), the signature radius
suppressor (`targetSpectrumBreakerBonus`), the interdiction nullifier
(`interdictionNullifierBonus`) and the warp core stabilizer (effect 8121).
Each activation carries one module-item keyed record: `Pending` until the actor
accepts it (no bonus, effect animation or cooldown), `Running` for the fitted
duration, then
`Cooling` for the module's fitted `moduleReactivationDelay`. Duration and
delay are read from the fitted module at admission and acceptance.

A bounded activation never repeats, whatever repeat count the client sends;
its `disallowRepeatingActivation` is read from the fit. A manual Deactivate
during Running waits for the nominal end. Forced stops: committed offline,
committed fitting removal or replace, offensive stop, reset or leaving space,
end the activation at once and start the delay. While a record lives, removing
the module from its fitted slot is refused (`CannotRemoveActivatedModule`,
then `CannotRemoveModuleReactivationDelayed2` with the remaining delay), and
activating again is refused (`ModuleReactivationDelayed2`) until the deadline.

The energizer additionally burns its own module to its effective hit points
once per activation; the damage stays after the effect ends, that Running
activation is not offlined by the burnt reconcile, and an unrepaired module
is refused by the existing burnt validation. The suppressor reduces the
ship's signature radius only; it does not break target locks. The nullifier
runs its real single SDE cycle and a hundred-second
`moduleReactivationDelay`, applying the ship's `warpBubbleImmune` bonus only
while it runs. The warp core stabilizer likewise applies its fitted bonus for
its fitted duration; its fitted reactivation delay governs cooldown (150 seconds
in the current SDE). Records live in
shared combat memory only; surviving refits, ship swaps, system changes and
logout need no database work on the running path and are cleared on server
restart.

## Ship modes

Bastion (`moduleBonusBastionModule`, effect 6658) and Sacribis
(`moduleBonusSacribisBastion`, effect 11692) use the same tracked record as
the duration-bounded consumers, but they stay on the ordinary repeating
cycle. `Pending` carries no fitted bonus, Godma start or effect animation.
The first acceptance, in the same actor turn, sets the fitted active bit,
publishes one Godma start and one current effect animation, binds the hull's
combat membership, and queues one native Stop. The fitted-active publication
is the one kinematics rebase. Later cycles reuse that generation; they do not
register again, emit another start, or stop the ship again.
Untargeted self modes retain their source admission and resource checks but
do not classify a future external victim for safety. Their offensive metadata
does not turn a Bastion activation in high-security space into a range weapon.

While the admitted module stays online and active, the ship cannot steer,
warp, dock, jump, cloak or take a micro jump. A manual Deactivate keeps
those restrictions until the current cycle retires. Ordinary offline and
removal of that module are refused while its effective
`disallowEarlyDeactivation` stays positive; another module on the same fit
is not. Heat burnout and destruction still force the module offline. A
normal stop, a forced stop and a dropped activation consume the record once.
A later activation of the same module is not cleared by the old generation.
The six published Bastion and Sacribis module types come from the loaded SDE
links. Ordinary weapons stay usable. The records are runtime memory and are
not resumed after a restart. No client walkthrough of the mode animation is
claimed.

Industrial (`industrialCoreEffect2`, effect 4575) and compact
(`industrialCompactCoreEffect2`, effect 8119) cores use that same mode
lifecycle. Their modifiers, fuel and duration come from the resident fit and
the loaded SDE. Each accepted cycle consumes its rounded cargo fuel through
the existing fuel transaction; insufficient fuel leaves the mode inactive.
The eight published linked module types are discovered from the loaded SDE.
A compressor captures its effective `activationRequiresActiveIndustrialCore`
(attribute 3265). When that value is positive, validation and the true actor
start both require a current admitted industrial or compact core on the same
ship. Pending, cooling, forced-inactive and replaced records are not a live
core. An ordinary requested stop keeps the core until it actually retires. At the core's actual retirement, the same membership immediately
withdraws a compressor that is still online, active and positive: the fitted
active bit and advertised facility go away in that turn. The compressor's own
cycle then publishes its Godma stop and effect retirement on its real clock.
A missing or zero requirement keeps the compressor's previous behavior. A
compressor admitted at zero and later changed to a positive requirement is
withdrawn with the core. Manual `CompressItemInSpace`
conversion is unchanged. Cargo fuel remains a per-consumption business
transaction; the mode and facility records add no durable write.

Ordinary triage (`moduleBonusTriageModule`, effect 6581) and Stellian triage
(`moduleBonusStellianTriageModule`, effect 12248) use that same repeating mode
lifecycle. Their modifiers, fuel and duration come from the resident fit and
the loaded SDE. The published consumers are Triage Module I (type 27951),
Triage Module II (type 4294) and Stellian Triage Module I (type 87527). Legacy
`triageMode` (4839) and `triageMode7` (4893) stay unsupported. Ordinary triage
raises the ship's max locked targets and suppresses owner-drone damage.
Stellian triage has no max-lock row and a zero drone-damage operand, so its
drones stay usable. Stellian also declares `disallowInHighSec` and refuses
activation in high-security space. Incoming repair, assistance and ECM stay
numeric resistances; neither mode sets shield or armor immunity. A manual stop
keeps the fitted bonus until the paid cycle retires. The first fuel shortage
publishes no start, and a shortage on a later cycle retires the running
generation. Forced offline retires that generation without the ordinary stop
wait. A replaced generation's terminal cannot clear the successor. The records
are runtime memory and are not resumed after a restart.

Siege (`moduleBonusSiegeModule`, effect 6582) uses that same repeating mode.
The loaded SDE links four published modules: Siege Module I, Siege Module II,
Strategos' Modified Siege Module and Abyssal Siege Module. The Abyssal module
is a real `CreateDynamicItem` result. Its duration, fuel and early-deactivation
values are the source module's inherited attributes, not the sparse result
template. The legacy siege seed (effect 4877) and the unpublished QA prototype
are not admitted. Each accepted cycle consumes its fitted cargo fuel through
the existing fuel transaction. A manual stop keeps the paid benefit and
restrictions until that generation retires. A repeat shortage retires the
generation without starting an unpaid cycle. Eject, boarding and storing the
active hull share one refusal while a fitted module's effective
`disallowEarlyDeactivation` stays positive; forced loss and departure do not.
The mode's XL turret, XL missile and capital local-repair modifiers reach
those consumers on their next fitted-input capture. Published Emergency Hull
Energizers (types 40714-40718, effect 6484) already use the duration-bounded
activation and module-burnout lifecycle; they are distinct from PANIC (6719).
The separate type 60119 and its effect 8186 are unpublished in the installed
static data and have no dedicated activation/burnout lifecycle.

Mutation attribute ranges retain both source endpoints in their declared
direction. Either endpoint may be larger; the server samples between them
without treating reversed numeric order as malformed data.

## Module map

All paths below are under `crates/space-sim/src/`.

- `services/effects/registry.rs`: numeric classification, scope and resolved
  effect metadata; `mod.rs` defines the kinds.
- `services/effects/lifecycle.rs` owns activation, cycles, repeat and stopping;
  `behaviors.rs` dispatches family validation, cycle work and cleanup. The
  family modules include `weapons.rs`, `repair.rs`, `capacitor.rs`,
  `propulsion.rs`, `mining.rs`, `ecm.rs`, `projected.rs`, `aoe.rs`, `bombs.rs`,
  `vorton.rs`, `cloak.rs`, `mjd.rs`, `compression.rs`, `tractor.rs`,
  `scan.rs`, `targeting.rs` and `salvage.rs`; `hacking.rs` serves hacking.
  `command_burst.rs` produces both charged fleet bursts and uncharged
  Phenomena pulses; `command_burst_fx.rs` owns their transient effect names.
- `services/fit/runtime.rs` holds the neutral runtime-modifier identities and
  the per-collection aggregate fold; `sde/dbuff.rs` loads the immutable dbuff
  collections (startup `sde_native.dbuffcollections`, 457 rows);
  `space/dbuff.rs` keeps the actor's timed source skylines, `expiry + 1`
  timers and scene-exit cleanup. Resident-fit application lands through
  `space/combat/inputs.rs`'s shared receipt.
- `services/effects/environment.rs` and `notify.rs`: effect environment and
  notification payloads; the shared `OnSpecialFX` encoder lives in
  `space/mod.rs`. `unsupported.rs` owns refusal diagnostics.
- `services/combat/` retains targeting, ammunition, health, damage and NPC
  state. `services/fit.rs` evaluates attributes. Space actor timers schedule
  cycle work.

- `services/effects/spool.rs` owns the pure ramp arithmetic, binding identity
  and the client's `graphicInfo` payload; `space/npc/spool.rs` keeps the NPC
  brain's bound ramp and sustained beam, and `space/combat/spool.rs` keeps the
  presentation-only HUD readouts on the actor's combat record.
- `space/asteroids.rs`: the solar-system actor owns asteroid identity, rock
  quantities, field batches and regrowth timers. `services/mining.rs` keeps
  yield settlement, specialized hold routing, inventory notifications and
  ledger facts; mining validation checks rock identity and sampled range in one
  actor query.
- Accepted player capacitor transfer inherits the helper's remaining weapons, PvP, NPC and legality timers. Neutralizers
  and nosferatu use the existing offensive aggression path. Reloads use the
  existing ammunition reservation and actor deadline mechanism. When an ancillary
  repairer stops with an empty magazine, compatible cargo charges are reserved
  for automatic reload; a running module does not reload automatically.
- Charge-sensitive cycles check pending reloads and guard consumption against the
  cycle-start fitted charge type. If a reload wins after capacitor discharge,
  the refused cycle refunds that discharge through the normal capacitor injection
  path. Recharge, intervening capacitor operations and the capacity clamp can
  change the final level before the refund; this is not an atomic reservation.
- `sde/dogma.rs` loads dogma data; `sde/dogma/python_effects.rs` supplements
  Python-only modifiers.

Salvage yield tables do not ship with the client: the server substitutes a
configurable random selection from published Salvaged Materials types. A fitted
salvager and a salvage drone share one recovery transaction. Chance and yields
are frozen for each attempt. Successful materials persist in the real cargo of
the ship or the drone. A temporary source does not delete a root that has no
row and does not read that root's database children; remaining ordinary loot
stays in the actor's replacement container. A persistent source keeps its
existing persistent claim and container path, including the existing
best-effort limit on live publication. That limit is not an NPC recovery that
repeats or a cold rebuild. Tractor beams read only the actor ball, static data
and the real source generation and range. A target that moves away still uses
the existing stop and follower cleanup.

Loot rights follow the same scene. A wreck or loot cargo container carries a
frozen `(owner, corporation, fleet, abandoned)` tuple on its slim row, and
`CmdAbandonLoot` flips only the abandoned flag for every current rights
holder. An unauthorized removal inside empire space owes the taker a suspect
flag that publishes only inside the committed transaction's finish; a take
whose commit cannot be proved stays the character's single bounded Unknown
until `GetClientStates`, a safety write or the next risky take settles it
once, and a restart discards the pending obligation like every other
Crimewatch timer.

Bomb and micro-jump heading follows moving velocity; when stationary it uses
the last GOTO direction, then the existing negative Z direction.

## Overload and heat

Overload uses the existing Fit category-5 modifier gate, not a separate bonus
evaluator. A module must have an overload effect, be online and unburnt, meet
its Thermodynamics requirement, and have an implemented underlying behaviour;
unsupported families remain refused. Single-module `Overload` and
`StopOverload` return `None` remotely. `OverloadRack` and `StopOverloadRack`
return lists of affected module IDs, even though the local rack-stop wrapper
returns `None`. Rack operations include weapon-bank members and validate the
set before changing it.

Starting overload on a running module takes effect at its next cycle start;
stopping takes effect at the current cycle end, which still rolls overloaded
damage. Starting an idle module primes it immediately, without a heat source,
so its first cycle is overloaded. Each running overloaded bank member is an
independent source. Effect and heat-source notifications occur at effective
boundaries: `OnHeatAdded` and `OnHeatRemoved` connect and disconnect sources,
not merely requested changes.

The system actor advances each rack's heat curve on its existing tick, settling
the old curve before source changes and at cycle ends. Connected sources add
their fitted heat absorption rates; capacity, generation and dissipation also
come from Fit. With incoming heat the curve approaches capacity exponentially;
without it heat decays exponentially and is rounded to zero at the cooling
cutoff. The HUD reports heat divided by capacity.

For each completed overloaded source cycle, the server uses the published
[EVE University master overheat damage formula](https://wiki.eveuniversity.org/Overheating)
as its damage policy, not as a client-provided formula. It rolls once for
each online recipient in the same rack:

`chance = clamp(heat / capacity, 0, 1) * (online high + medium + low modules) / (high + medium + low + rig slots) * attenuation^distance`

Slot counts and attenuation are fitted values. Distance is the absolute
physical slot difference without wrapping; empty and offline slots still count
in that distance, but offline modules cannot receive damage. A successful roll
adds the source's fitted `heatDamage`, capped at the recipient's fitted hit
points. Fit already applies Thermodynamics to `heatDamage`; no separate skill
multiplier is applied.

Module damage uses the existing item attribute 3, without a schema change.
Each completed source rolls against the resident Fit in the owning actor:
there is no SQL, market lock, cold fit load or Lua callback for heat damage.
Burnout immediately offlines the module and stops its activation or weapon
bank, without burning healthy bank members. Effective fitting, active-state,
online and damage notifications take effect in the actor.

Dirty module damage and burnout join the existing position/condition/loaded
snapshot transaction and acknowledge only the captured membership and revision.
The same captured module batch is settled inside docking, ship-change,
departure, loss, refitting and repair transactions before their cold decisions.
Weapon-bank removal is saved with the burnout, not in a separate cycle write.
Frozen boundary snapshots also carry clean live module scalars: a destination's
prepared cold fit may precede the final freeze. Those readouts restore damage,
online state and burnt bank removal without asking SQL to rewrite clean rows.
A crash can lose module condition not yet checkpointed, like other actor-owned
resources; the ordinary snapshot durability window applies.

Station repair and GM space heal restore module damage without bringing a
burnt module online. Space heal holds the existing checkpoint gate through its
transaction and guarded actor publication, so an older snapshot cannot restore
the damage it repaired. It resets rack heat without changing overload
membership or pending boundaries. Delayed samples covered by that reset are
discarded without stopping an ongoing cycle; a genuinely invalid activation
still fails.

Nanite repair paste (type 28668) repairs module heat damage in space: the
module button's Repair entry calls `InitiateModuleRepair` or
`InitiateModuleRepairMany`, and `StopModuleRepair` ends it early. One
transaction charges the paste stacks in the cargo hold only, following the
client's `GetBaysToCheck` and `FindNumUnitsToRepairModule` formula
`ceil(damage * computedBasePrice / hp * shipBrokenModuleRepairCostMultiplier /
pasteBasePrice)`. A system actor timer finishes the repair after
`damage / moduleRepairRate` minutes; an early stop or leaving space settles
the elapsed share instead, capped at the paid amount with no refund. A module
under repair cannot be activated or put online, a running module cannot start
a repair, and a burnt module stays offline after being repaired. Repairs in
progress are process state and are lost on restart; the paste was already
consumed.

Rack heat, priming and overload are runtime-only: they reset on docking, jump,
logoff, leaving the ship or server restart, but persist through warp. Reset on
docking is server policy, unlike the public wiki's docked cooling behaviour.
NPC overload, tether repair and structure repair are unsupported.

## Drones

Drones share the sequential NPC/drone worker, effect registry and Fit evaluator.
Their persistent inventory item ID is also their space ball ID; drones have no
pilot character ID. Position and damage are persisted lazily. Orders, control
and pending mining yield exist only at runtime; cargo a salvage drone has
recovered is durable inventory. Reconnecting to drones is not supported.
An owner may order an uncontrolled owned drone to ReturnBay: its
truthful owned state suppresses the client's manual Scoop option. Abandoned or
stateless drones can be manually scooped.

Mining and salvage drones have no mass or agility in the static data; the server gives them the common light-drone values (3000 kg, agility 100).

Published category 18 drones have no maxTargetRange or scanResolution rows,
and both attributes default to zero. Zero max target range adds no drone-local
lock limit; zero scan resolution locks immediately in action range. Owner
control range and action range remain enforced, and positive values retain
their normal limits and shared lock timing.

Drone launch preferences are synchronized by the client before a menu launch
(`ui/services/menusvc.py:3613-3615`, `environment/godma.py:2342-2363`);
individual preference changes also send patches, with initial values from SDE
attribute defaults (`ui/inflight/drones/droneSettings.py:8-25`). The server
keeps the validated aggressive and focus-fire preferences per character only in
memory, preserves untouched fields on partial changes, and clears them on logout.
Until synchronization, drones use passive, unfocused behavior. No preference
persistence or real-client verification is claimed.

Aggressive idle controlled drones react only to accepted incoming attacks against
their owner's piloted ship, using the same aggressor roster as Guard. Current
live visibility, fitted control and action range, lock, jam and existing legal
retaliation gates still apply. With focus fire, all idle drones select the lowest
eligible aggressor ID; without it, sorted idle drone IDs are distributed
round-robin over sorted eligible aggressor IDs. Explicit work, return and
delegated orders are not retargeted. This deterministic selection is server
policy: the client names the checkbox and hint but specifies no algorithm.
An Assist or Guard cycle clears its delegated order when the delegate leaves the owner's fleet, is absent, warping or cloaked, before combat source admission and on revalidation before applying the cycle.

Mining drones physically carry pending intent to the ship; asteroid extraction
and hold delivery commit together at contact. A full hold changes neither.
Drone deaths do not grant NPC rewards. Accepted player-owned remote assistance
inherits the owner's remaining weapons, PvP, NPC and legality timers. NPC assistance does not.

Salvage drones run the same wreck recovery as the salvager module. `CmdSalvage`
takes an optional target: an explicit locked wreck is worked once, while a
`None` target selects the owner's nearest visible wreck to the mother ship at
command time and reselects it at each work boundary; that standing automatic
intent survives a one-shot explicit order and is cleared by any non-salvage
order, control loss or abandon. A successful end commits the yield to the
drone's own cargo first; the drone then flies home and the real children move
into the ship's cargo hold at contact, so the ship never holds materials the
drone did not first carry. Salvage-drone stop-and-hold delivery is the closest
faithful substitute for the unshipped original behaviour: a full hold at
contact, at return-to-bay or at scoop, and cargo owned by someone else, refuse
the whole move: root and children stay in space, the pilot hears the refusal
once, and only the next player command retries; there is no automatic jettison,
ownership change or timed retry.

## NPC capacitor assistance

NPC capacitor transfers select another live NPC brain in the same system. If
the source belongs to a spawn group, the recipient must share one of its groups;
otherwise it must have the same ball owner. The hostile player target is never
an assistance recipient. Among recipients with a non-full capacitor and a
positive optimal/falloff range multiplier at sampled surface distance, the
lowest recharged capacitor fraction wins, with item ID breaking ties. No
eligible recipient means no transfer. The existing NPC effect timer drives the
attempt; the commit rechecks the hostile target generation, recipient
eligibility and range. NPC assistance does not generate Crimewatch flags.

An accepted illegal offense is recorded once, at the real payload: a turret
shot including a genuine miss, a missile at launch, and each actually accepted
area victim. The record uses that action's native identity. A refused, stale
or unfired action records nothing, and a later preference change does not
remove a record already accepted. A corporation target changes the aggressor's
security without a character kill right.

## NPC local repair

An NPC repairs shield and armor on one shared timer captured at spawn. The
cycle keeps its five-second floor; only longer legacy durations raise it. A
finite positive legacy `entityShieldBoost*` or `entityArmorRepair*` amount is
rescaled at spawn by the shared cycle over that layer's own finite positive
duration, so the admitted amount matches the SDE nominal rate. A missing,
non-finite or non-positive duration, or a non-finite conversion, keeps the
original legacy amount. A type that instead carries `npcBehaviorShieldBooster`
(SDE 6990) or `npcBehaviorArmorRepairer` (SDE 6884) supplies that layer's
amount only when no finite positive legacy amount exists: the behavior amount
is scaled the same way over its own duration. Missing, non-finite or
non-positive behavior amounts or durations leave the layer at its legacy
value. Shield and armor still share that one timer; independent burst timing
is not supported.

## Electronic jamming

Targeted ECM requires a live locked target, neither ship in warp, and positive
range strength. The victim's strongest positive effective racial sensor selects
the matching racial jammer strength. Jam probability is that strength times the
shared range multiplier divided by the effective sensor strength, capped at one;
invalid or non-positive strengths cannot jam. ECCM and other fitted sensor
modifiers increase the effective defense through Fit.

Burst jammers require no lock and ignore any supplied target. They attempt each
eligible ship in the burst radius except the source, recording aggression for
each player victim regardless of the roll. Successful jams clear existing and
pending locks and prevent new locks until expiry. Jam state is transient: each
source/module has its own expiry and refresh generation, and overlapping jams
keep the target jammed until the last live record expires. Stopping a module
does not cancel a successful jam's chosen duration. Runtime state is lost on
restart.
An offensive turret, missile, projected module, neutralizer, nosferatu or targeted ECM reserves its canonical owner before capacitor, fuel or ammunition. Burst reserves one shared source and one slot per original victim, not a source worker. Booster, transfer and repair reserve none.
Capture does not replace an owner already on the member. The consumer takes it, and a refusal before payment drops it.
The native mutation accepts or cancels that owner in the same actor turn, before the reply. A Burst pulse resolves each original victim's own slot there. A stale or refused victim cancels only its unpaid slot, and an already accepted slot is not aborted.
Residual unpaid Burst slots are aborted and the shared source is finished once before the reply. If a later victim cannot be admitted, the earlier unpaid slots of that pulse are aborted first.
A missile registration result is not its damage. `Registered` means the flight was inserted and its launch was queued; the terminal callback still owns impact, expiry and miss. `Rejected` finishes that terminal once before the refusal.
`Full` is the bounded source and replay admission. The deferred sender is ordinary task capacity, not a per-victim bound and not an atomic multi-job reservation.

## Wire contract

`OnGodmaShipEffect` carries eleven arguments: `(itemID, effectID, time, start,
active, environment, startTime, duration, repeat, error, actualStopTime)`.
The environment is the eight-element list `[itemID, charID, shipID, targetID,
otherID, [], effectID, structureID]`. A loaded charge or script is identified
by its client sublocation tuple `(shipID, flagID, typeID)` in `otherID`, not
by the database item ID; absent values are `None`.

`OnModuleAttributeChanges` contains entries `(OnModuleAttributeChange, owner,
item, attribute, time, new, old, None)`; a charge quantity change uses the
same sublocation tuple as its item. `OnSpecialFX` carries fourteen arguments:
`(shipID, moduleID, moduleTypeID, targetID, otherTypeID, guid, isOffensive,
start, active, duration, repeat, startTime, timeFromStart, graphicInfo)`;
`otherTypeID` is the charge type or wormhole class, and `duration` is an Int
for space transitions and a Float for module and GM effects.

`OnEwarStart` and `OnEwarEnd` each carry four arguments
`(sourceBallID, moduleID, targetBallID, jammingType)`. The last argument is a
client string slot, selected from effect chance flags and the effect-ID slot
table, not a numeric effect kind. A blocked warp returns `CustomNotify`.

`OnJamStart` carries `(sourceBallID, moduleID, targetBallID, "electronic",
startTime, duration)`; `startTime` is FILETIME and `duration` is milliseconds.
`OnJamEnd` carries only the first four fields. Both identify an individual
source/module jam. The corresponding electronic `OnEwarStart` and `OnEwarEnd`
use the four-field EWAR contract above.

## Sustained effects and scene replay

A sustained effect is one the client keeps drawing while its cycle runs:
fueled local repair, remote repair, capacitor transfer, neutralizer,
nosferatu and capacitor booster animations, ECM, mining and cloud-mining
beams, salvage, the cargo, ship and survey scanner beams, tractor beams and
paid Entosis links. When an observer enters a scene, or a ship becomes
visible by uncloaking, every such effect that is still inside its checked
deadline and whose source and target that observer can see is replayed: the
wire event carries the original duration and original start time and reports
the remaining repeat count and the current cycle phase, rather than
claiming a fresh start or passing the total remaining time as a new
duration.

Transient effects are never recorded for replay: turret and missile shots
and launches, smartbomb, bomb and burst-jammer pulses, Vorton chain strikes,
per-shot NPC effects, micro jump field engagements, jump, cloak and warp
transitions, explosions and the
native missile-launch effect. Private GM preview effects are not part of the
public replay, and no animation is synthesized for a module that has no real
effect to report.

Each real sustained start records one actor-owned entry with a single expiry
at `start + duration * repeats`. When that deadline passes, or the
activation stops or is dropped first, the actor sends the authoritative stop
itself; an expiry or stop left over from an earlier activation never touches
a later start on the same module. Replays use the same 14-argument
`OnSpecialFX` event as live fire; there are no per-observer copies, no
renewal timers and no history of shots or explosions. The bookkeeping lives
in actor memory and adds no recurring database work and no immediate ship
writes; the recurring debts listed in [limitations](limitations.md) are
unchanged.

Replaying reproduces the wire values, not the client's rendering: model
loading can defer an effect, graphics families interpret the phase field
differently and network latency applies as usual, so frame-exact
synchronization with what the observer missed is not promised and has not
been exercised against a running client.

## Fit evaluator data and scope

Fit evaluates character, ship, module, charge and skill nodes alongside active
brain items, drones and explicitly supplied incoming projections. Brain items
are limited to character-owned implants in flag 89 and boosters in flag 88;
hangar and cargo items do not apply. Player implant plugging and booster use
RPCs, including booster lifecycle, remain with skills-complete and are not
implemented here.
Character item info transmits base character attributes because the client
applies the compiled brain afterward. Effective character and training
attributes come from the same Fit evaluator, so implant bonuses are applied
once rather than doubled.

In space the client brain uses the live actor's prepared-fit gate when it
can supply the result. Otherwise it cold-loads the projected fit without
installing or replacing actor state. Docked reads keep the cold load.

Modifier evaluation covers item, location, group and required-skill domains,
including character-location brain items and drones. Operation 8 applies
unpenalized percent modifiers; special operation 9 derives skill level from
skill points and rank. Category-5 overload modifiers are evaluated only when
the snapshot marks a node overloaded.
Ordinary numeric evaluation retains per-fit memoization, not a persistent
keyed cache with invalidation. Client stacking penalties independently truncate
the strongest upward and downward modifiers to eight each.

`Fit::load_projected` is the single loading implementation. Each incoming
effect carries source-effective module operands and separate charge/script
operands, so equal attribute IDs on the two nodes do not collide. The target
evaluates only that effect's target modifiers; it does not load the source
ship. In space, `Fit::load_in_space` atomically snapshots incoming projections
and the target revision from the system actor; `Fit::load` remains for
non-space and character-only loads. Deferred fit and kinematic commits check
the revision, including at destiny application; warp entry retries when its
snapshot becomes stale rather than committing an obsolete permission.
Warp speed uses the same Fit attempt as scramble status and its projection revision; accepted requests retain that speed through alignment and flight.
Ordinary warp uses the current fitted warp capacitor need, capacity and recharge rate at activation and debits the same in-memory balance as module effects. A positive partial debit shortens that ship's route proportionally; only a full arrival can trigger the destination callback. Zero need bypasses capacitor charging, including when the capacitor is empty.
When an incoming projection makes the cached effective warp scramble status positive,
an action cancels a pending or aligning warp at the next destiny boundary. It is
fenced to the target's membership and leaves an already active warp untouched.
Hull resistance and both disruption and scrambling use the same Fit evaluation.

Once every modifier has run, the final effective value of the twelve shield,
armor and structure damage-resonance attributes is raised to the configured
`combat.resonance_floor` (default 0.05). Values consumed as further modifier
sources, such as incoming-projection and brain operands, keep the unfloored
result, while combat damage multiplies the same floored coefficients the pilot
sees.

Projections are transient, target-keyed system-actor state, indexed by source
module: each cycle replaces that module's contribution. Stop, target loss,
expiry and source or target departure remove the relevant contribution.
Finite cycles expire after their duration plus exactly one destiny tick of
grace; an indefinite duration has no expiry. Refreshes rebase the resident fit
in place inside the actor and queue kinematics through destiny. Runtime state
is lost on restart.

Queued kinematic changes accept finite positive mass, finite positive agility
that remains finite and positive as a 32-bit float, and finite nonnegative
maximum speed that remains finite as a 32-bit float. Rejected values leave the
corresponding ball property unchanged and produce no property action. Accepted
changes do not instantaneously reset or scale velocity.

A scram-blocked microwarpdrive is removed from the active Fit input immediately,
while its running cycle remains owned until the normal stop publishes the real
stop notification and performs its teardown. Ordinary deactivation continues
to affect Fit until the cycle ends.

The deterministic projection range multiplier uses sampled surface distance: strength
is 1 through inclusive optimal, then `0.5^(((distance - optimal) / falloff)^2)`.
Optimal is clamped to zero; non-positive falloff is a step to zero beyond
optimal, and non-finite inputs yield zero. This is strength scaling, not a hit
roll. Player and NPC projections share this path and the Fit modifier evaluator.
Generic NPC effect modules have distinct process-local identities and independent
actor timers; target generations prevent stale queued cycles from restoring a
lost projection. No real-client walkthrough is claimed by this documentation.

NPC shots snapshot incoming projections from the actor and evaluate their type
with the same Fit evaluator. Turret optimal, falloff and tracking, and missile
velocity, flight-time, explosion velocity and cloud-size multipliers are consumed
by NPC weapons. Missing turret range attributes retain the existing NPC
fallbacks. Missile multipliers use the type or dogma metadata default, falling
back to one if neither exists.

Sensor damping refreshes NPC scan resolution and dogma maximum target range
under the projection revision guard. The latter is enforced when the type
supplies it or dogma metadata supplies a positive default, independently of
the AI aggro range. Removing a
projection restores the base values. An existing target outside the refreshed
limit is lost; a pending lock retains its original deadline, while later attempts
use the refreshed scan resolution.

Player target locks share the surface-gap formula through one stricter gate:
admission, the scheduled completion and every existing system tick require the
pilot's current ship, a distinct visible target and a sampled surface gap
strictly inside the freshly fitted maximum target range. The running tick
drops a completed lock that fails the check, sends the usual lost payloads
and removes the matching outgoing projections; pending attempts are decided
only by their own deadlines. Always-present scene membership never extends
range. NPC targeting rules are unchanged.

## Ship stances

Six hulls expose tactical stances through the client's `shipmode/` protocol:
Confessor, Svipul, Jackdaw, Hecate, Skua and Anhinga. The current stance is a
real hidden mode item the hull carries at `inventorycommon/const.py`
`flagHiddenModifers` (156); `game.ship_stances` records only the previous
stance key, the accepted switch time and the next admitted switch time, all in
FILETIME. `shipStanceMgr.SetShipStance` replaces the mode item and applies it
immediately in one transaction; the next switch waits out a deadline computed
from the hull's effective `stanceSwitchTime` attribute (1985) as evaluated
before the switch, so Skua's shorter SDE value applies. A request for the
current stance succeeds without touching the item, the timing or any
notification, even mid-cooldown.

The mode item is an ordinary passive-effect source for the shared Fit
evaluator: its SDE modifiers apply to the ship, its modules and its charges
under the normal stacking rules, and no fake online or activation state is
used. The owner sees the real singleton row in `List` of flag 156, and every
prepared ball carries the persisted `shipStance` slim tuple
`(oldStanceID, time, newStanceID)`; a committed switch additionally notifies
the owner with `OnStanceActive` and patches the live ball's slim. Assembly,
GM hull creation and spawn, boarding, stored-ship launch, persistent-ship
loading and the owner's first hidden list each initialize the default mode
and timing inside their own transaction when absent. The state survives
relog, jumps, system unload and restart. Repackaging deletes the mode item
and clears the timing so a later assembly returns the default, and a loss
drops both without listing the item in the killmail, valuation or recovery
manifest.

Anhinga's modes change the hull's effective micro-jump reactivation attribute
(669) through the same Fit, and the tracked micro-jump consumers capture that
effective value at acceptance, so the changed delay applies.

## Weapon accuracy and application

Turret accuracy follows native `Ballpark.cpp` `GetAccuracy`: with center
distance `d`, relative position `r`, relative velocity `v`, surface distance
`s = max(0, d - sourceRadius - targetRadius)`, and angular speed `ω` derived
from relative motion, the chance is `0.5^((ω * optimalSigRadius / (tracking * targetSig))² +
(max(0, s - optimal) / falloff)²)`. Identical balls, missing balls, negative
optimal and zero center distance yield no hit. Two deliberate NPC-compatible
deviations handle missing or zero stats: zero falloff is a step (zero
range term inside optimal, a miss outside), and zero tracking omits the
angular term. Target signature uses the positive cached ball value, then its
type's signature, then the SDE attribute default.

A fitted player turret bank (a weapon group of more than one turret) resolves
each volley as one grouped shot, a server policy. The round first revalidates
the shared source and target once inside the actor; an invalid source or a
lost target cancels the volley before any consumption, roll or report, and no
member fires at a replaced identity. Each member then consumes its own charge
in module order through the existing per-member charge transaction; a failed
or empty consumption excludes that member. A member whose consumed charge type
differs from the type captured at cycle start is excluded rather than fired
with its stale packet, while a member's last charge still fires from the
packet captured before its resident charge node is removed.

Each remaining candidate is admitted once as a combat attempt owned by its
real member's replay generation and sequence. The volley rolls once inside the actor
on the master's captured roll inputs (optimal, falloff, tracking and optimal
signature) and applies the sum of admitted members' captured typed raw
damage, which already carries each module's effective multiplier. The first
admitted attempt carries it under master attribution and weapon type: a bank
whose master itself failed still reports under the master while the
contributing slave's own replay identity stands. Each observer receives one
`OnDamageMessage` with `isBanked` true and the master's weapon type,
including a miss (zero damage and quality) and a fully resisted hit (zero
damage at the rolled quality). One surviving participant still reports
banked; with no admitted member there is no roll, damage or report.

Any capacity refusal while preparing or applying a banked volley cancels the
whole round: every armed attempt closes once, nothing is damaged or reported,
and the canonical refusal stops the cycle through the normal error path. The
one exception is the mismatch fallback: a candidate whose direct-damage
kind or roll inputs differ from the captured master's, or whose consumed
charge differs from the first consumed candidate's, resolves each admitted
member per member as an ungrouped bank, logged at DEBUG with master,
member, field and both values and reported with `isBanked` false. A later
member's capacity refusal preserves earlier committed damage and reports,
then stops the cycle normally. Raw damage differences never select it; inputs
are compared exactly rather than averaged. Singletons, NPC, drone and missile
shots, and per-member capacitor, heat and shot effects, are unchanged. The
volley runs on resident inputs and actor state with no new per-cycle database
read, fit reload or member collection; each member's ammunition consumption
keeps its existing transaction, listed in [limitations](limitations.md).

The precursor disintegrator (`targetDisintegratorAttack`, SDE 6995) spools its
damage bonus over accepted shots, matching the client's `triglavianBeam.py`
repeat semantics: the k-th admitted shot applies `raw * (1 + min(k * step, maximum))`
from the fitted `damageMultiplierBonusPerCycle` and `damageMultiplierBonusMax`.
The ramp binds once per activation to the shooter's combat membership, the
activation's own generation and the locked target's incarnation; a replaced
incarnation never inherits the bonus. A rolled miss and a fully resisted
accepted hit advance it; a refused guard, an unadmitted member, a mismatched
identity or an out-of-optimal gap never fires and never advances it, and a
spooling beam breaks rather than resolving beyond optimal. A player singleton
shot returns the committed ramp and the bonus it applied; in a bank each
member's own ramp scales its own raw inside the shared turn and every really
fired member advances once.

NPC brains keep the same ramp per target-lock generation and publish the
sustained beam effect from the SDE effect's GUID on the first accepted shot.
A bound NPC shot that cannot fire ends its ramp and beam inside the same actor
turn, target loss ends both outright, and a disintegrator whose resident fit
deals no damage ends them on the capture turn. The displayed ramp —
`damageMultiplierBonusCurrent` and `damageMultiplierBonusMaxTimestamp` — is
presentation only and never persisted: bound members register it at capture,
really fired shots publish it, a stopped activation's leftovers are skipped by
the cold `ship_info` prime, and clearing reports zeroed attributes for the
closed generation only.

Missile application at impact uses target absolute speed and signature:
`sig_f = signature / max(aoeCloudSize, 1)`, and
`vel_f = (sig_f * aoeVelocity / speed)^aoeDamageReductionFactor`;
damage fraction is `min(1, sig_f, vel_f)`. Zero speed or zero explosion
velocity sets `vel_f` to one.

Vorton chain strikes apply that same missile formula in place of any turret
mechanic. EVE University Vorton mechanics, the SDE dogma operands and the
shared `missile_applied` helper are the formula authority here; no client or
third-party formula is claimed. Inside one actor settlement the primary and
every arc target are sampled independently for effective signature and
absolute velocity, and each takes its own `raw * application`: no tracking,
falloff, hit chance, random miss or wrecking roll exists. The module's packet
carries the charge's typed raw damage times the effective module damage
multiplier, plus the module's own effective explosion radius, explosion
velocity and damage-reduction factor. SDE `VortonArcRange` and
`VortonArcTargets` bound the arc search around the primary, nearest first,
the count including the primary; arc admission adds no range gate of its own.

NPC `entityChainLightning` (SDE effect 8088) classifies as the same Vorton
kind and shares this entire path: the NPC brain admits it as a tracked
effect, its packet is captured from the in-memory hull fit at the ship key
with no charge, and the same missile application and area settlement apply.
The hostile primary is prepended to the victim list explicitly; every
secondary arc reuses the broad smartbomb area policy (inclusive sampled
radius around the primary, source excluded, no per-candidate hostility,
category or cloak filter) capped by the fitted arc count. Source and primary
admission stay under `npc_projection_valid`; a stale source or target
finishes and releases the admitted attempt without applying damage.

A missile hits by actual arrival: each one-second destiny segment sweeps the
missile's path against only its designated target's path, and contact occurs
when the two ball spheres touch; the contact radius is the sum of the two
ball radii, independent of signature radius, explosion radius, third-party
balls and the `space.collisions` setting. The missile's lifetime is the
`explosionDelay` frozen at launch, in milliseconds from the moment the
launch action applies inside the system actor; a raw contact must be
strictly earlier than expiry or the flight ends in a miss. When a tick runs
late, the actor first replays the missed segments and queued actions in the
existing order and then resolves contact and expiry through one terminal
resolver, so a valid earlier contact still wins over an expiry timer that was
already due, while a departure accepted before the resolver runs still
cancels a numerically earlier contact. The hit reads the target's cached
signature, owner and membership at that actor boundary, and the target's
exact segment velocity at the contact fraction. A target's true warp,
successful cloak, accepted dock or jump, or removal cancels an unhit flight;
the launcher's true warp, successful cloak or removal cancels it too, but an
accepted dock or jump does not. A missile that loses its target or launcher
keeps flying straight until its lifetime ends and can never hit; a cancelled
flight is never re-armed, and an acceptance that later fails does not bring
the flight back. In-flight missiles are transient actor state and do not
survive a server restart.

Missiles and bombs are also damageable while they fly. The system actor keeps
one profile per live ball in its own registry, built at launch from the charge
type already loaded in the SDE and removed by the same terminal that ends the
flight. The profile is not a ship combat record: it produces no contribution,
combat fact, killmail, loot, bounty or durable loss, is absent from the ship
snapshot, and does not survive a restart. The ball's presentation health stays
the launch fraction and is not this hit-point authority. No new wire encoding
reports the remaining structure.

The profile has structure capacity only. Shield and armor capacities are zero,
so the shared layer absorber passes every point into structure and keeps the
same overflow. Structure capacity is dogma attribute `hp` (9). The four
structure resonances are `structureEmDamageResonance` (113),
`structureThermalDamageResonance` (110), `structureKineticDamageResonance`
(109) and `structureExplosiveDamageResonance` (111), in that raw-damage order.
Each value uses the shared static read: the type row, then the dogma metadata
default, then zero. A profile is refused unless
structure capacity is finite and positive and the resulting condition passes
the shared ship validator. In an actor that has an SDE, that refusal cancels
the launch before the ball or the registry entry exists and completes the
launch callback once as a miss. An actor with no SDE, used only by motion
tests, still launches a neutral ball and registers no profile. The missile
launch arguments are unchanged. A bomb's one callback now carries an optional
centre: `Some` is a real detonation, `None` is every other ending.

A bomb detonates only from its own delay resolver, and only while that flight
and its ball token are still current. The resolver takes the callback, samples
the centre, clears the profile, destroys the ball, and then reports the centre;
the callback applies the existing sampled area damage and does not destroy the
ball again. Lethal damage, scene removal, a refused launch and a stale or
replaced timer never sample a centre. Lethal damage takes the profile and the
flight callback first, destroys the ball, and completes the callback once as
a miss, so the removal hook finds an empty registry and cannot run it twice.
A missile's own contact still reports its impact after the profile is cleared;
invalidation, expiry, removal and a launch that cannot apply report a miss.
No runtime verification against a client is claimed.

A smartbomb pulse hits every in-range projectile with no friendly, ownership,
corporation, alliance or fleet filter, using the same source exclusion,
sampled position and inclusive radius as a ship. The pulse's base typed damage
is what the projectile receives; there is no turret roll. Ship plans, when the
pulse has any, are admitted and committed first. A pulse with only projectiles
uses the same source, clock and replay admission and releases its empty claim
at once. Only after that admission succeeds, and in the same actor turn, does
each listed projectile take the base damage. A refused, replayed or full pulse
finishes the attempt and leaves every projectile unchanged. A non-lethal hit
keeps the projectile in flight. A lethal hit uses the shared terminal above
and never enters a ship damage plan or loss settlement. No client walkthrough
of this pulse is claimed.

The registry and its apply operation are the one shared capability. A
Defender launcher loaded with a Defender charge (launcher group 512, charge
group 88 with the defender charge effect) launches at the nearest
non-friendly bomb whose remaining flight path brings its blast over the
launching ship, within the Defender's own flight range; ordinary missiles
are never targeted. Friendship is same pilot, corporation, alliance, war
faction or fleet. The bomb is removed without detonating when the Defender
reaches 5 m of it; there is no hit chance. Any later area consumer, such as
an Abyssal point-defense effect, must call this capability rather than keep
a second hit-point map, damage formula or flight callback.

GMs can use `/hitchance <targetID>` to inspect each fitted turret's item and
type IDs, center and surface distances, relative speed, angular speed and its
squared value, fitted tracking, optimal signature, target signature, optimal, falloff and resulting
chance. Values have at least 17 significant digits for hand evaluation of the
native formula. Both balls are sampled together, and the source Fit includes
incoming projections. This is a diagnostic, not a client UI comparison or a shot.

### Breacher pods

The Tholos and Cenotaph breacher pod launchers (group 4807, `useMissiles`)
load SCARAB pods (group 4808, `dotMissileLaunching`). At activation the
module's `validTargetWhitelist` attribute names a type list
(`BreacherPodValidTargets`): the locked target's type must be a member,
which admits ship and structure categories minus the excluded groups; any
other locked target is refused with a notification. The client performs no
local check, so this gate runs in activation validation.

A pod flies like an ordinary missile: same projectile ball, same steering,
the same interception and departure cancellation rules, and it can be shot
down. Contact never resolves typed damage; the launch's combat attempt
finishes as a zero-damage miss report and the contact instead registers a
damage-over-time application on the target's system actor, carrying the
attacker, the source ship and its combat membership generation, the
launcher module, the launcher type and the fitted expiry, per-tick maximum
damage and per-tick HP fraction (`dotDuration`, `dotMaxDamagePerTick` times
the module damage multiplier, and `dotMaxHPPercentagePerTick` clamped to
`[0, 100]`). Registration notifies the victim pilot and the attacker with
`OnDotVictimUpdated`, a `(targetID, set(DotApplicationInfo))` pair encoded
as a Python `set` of `dotWeapons.common.dotAppInfo.DotApplicationInfo`
instances.

Each registered target re-arms a one-second actor timer
(`dotRegistry.py` `DOT_TICK_RATE_SEC`). A tick drops expired applications
and every application whose source is gone (a different piloted ball or a
changed combat membership) then evaluates the client's
`dotUtil.GetEffectiveDamage` for each survivor,
`int(min(ratio * (shieldMax + armorMax + hullMax), maxDamage))`, multiplied
by the target's `breacherPodDamageResistance`. Only the single strongest
application deals damage that tick, with the currently active application
winning ties; nothing stacks. Damage is flat: it ignores the target's
resonances through `Absorption::Flat` and spills shield, armor and hull
through the shared `apply_damage` authority, keeping contributions,
killmails and loss settlement on the one path. An active-application switch
re-notifies both pilots, every tick reports `OnDamageMessage` to both
sides, and the slim field `dotHpPercentageApplied` (`100 * dealt / total`)
republishes on a change past the client's 0.001 tolerance. The last
application leaving a target deletes the field and sends the empty set.

Applications are actor-transient: docking, gating, logging off, unloading,
or a ship or pod-source death takes the ball out of the actor and removes
the entry, while an in-system warp keeps it (the ball stays). A source ship
leaving the actor or swapping ships withdraws its applications at once;
the shared damage authority requires a live source each settlement, unlike
retail, which may continue ticking after the source departs. Nothing is
persisted and nothing survives a restart. Skill-scaled pod attributes are
already effective at registration, and any producer of
`breacherPodDamageResistance` applies to the tick without further work.

### Breach Control

`moduleBonusBreacherPodDamageControl` (effect 12916) is the disposable damage
control of the breacher pod ships. One accepted activation pays its fitted
capacitor, then in a single transaction writes module damage equal to the
module's effective hit points, offlines the module and publishes the fitting
boundary; after commit it lands the module's
`breacherPodActivatedDamageReceivedPercentage` as a timed runtime source on
the ship's dbuff collection 2600, which folds into the ship's
`breacherPodDamageResistance` for the module's effective duration. The landed
source is actor-transient: it expires on its own deadline independent of the
module, leaves with the receiver and never survives a restart. The committed
burnout never rolls back. If the ship has left or changed hands the landing
is only skipped with a warning, and a burnt module refuses online and
activation until repaired.

## Carrier fighter source integration

Carrier slots use their real fighter item, slot and controlling pilot, not a
synthetic fitted module or an NPC identity. The source dispatches the currently
referenced carrier effect families through the following shared mechanisms:

| Effect IDs | Native mechanism |
|---|---|
| 6465, 6431 | Member sub-hits, shared missile application and range, native damage/loss receipts and hit reports |
| 6440, 6441, 6439 | Typed projections, effective fit modifiers and native propulsion/defense rebasing |
| 6442 | Slot-owned spool, shared resident-key blockers and queued native micro-jump relocation |
| 6435, 6436, 6464 | Existing projected electronic-warfare and scramble authority |
| 6437 | Existing ECM admission, sensor defense and probabilistic result |
| 6434 | Existing capacitor-neutralization admission and drain |
| 6485 | The ordinary damageable bomb flight and signature-scaled area terminal |
| 6554 | Proven source-cohort expenditure, followed at most once by native target damage using ordinary thermal attribute 118 |

ECM racial strength and web/tackle speed penalties are per-member operands.
The adapter captures the current living member count with the resident operands,
sums ECM strength for one native roll, and sums each speed penalty with a -100%
floor before the shared range, resistance and stacking evaluator. Tackle and
warp-disruption point strength remain squadron-scoped; neutralization uses its
declared effective amount without an inferred member multiplier.

An order reserves no charge merely by being queued. The first accepted native
effect spends the participating members' slot resources and starts its cooldown;
HP and resources remain in the same canonical squadron checkpoint. A generic
successful asynchronous return is not an effect-start or transaction receipt.
Ordinary modules keep their original activation identity, while internal fighter
projections and sustained presentation use the typed fighter-slot identity.
Presentation shares the order's cancellation generation and existing scene,
expiry, replay and departure paths; historical shots and explosions are not
replayed as current effects.

The two verified fighter weapon effects, 6431 and 6465 with `effects.Laser`,
encode the real fighter as `shipID`, the integer ability slot as `moduleID`,
the real fighter type as `moduleTypeID`, and retain `graphicInfo.abilitySlotID`.
Other families keep their real item identity. A weapon slot is transient, never
a Current replay record; deactivation stops future shots, not an immediate or
timed stop for a shot already sent. Encoder stop specimens are not production
deactivation messages. Ordinary item encoding retains the same fourteen fields.

Kamikaze is deliberately cost-first. Its original actor-owned member-loss batch
retains a once continuation; only explicit source Committed proof and a matching
original batch take can invoke it before source removal. Rollback does not fire;
Unknown retains the original batch and wake ownership. The current unlimited
terminal slot has no additional finite charge or cooldown: the cohort is its fee.
The callback uses the original accepted source facts and current matching target,
not a new live-source admission or an expenditure token carried across SQL.
After native target acceptance it publishes Activated/Deactivated without
recreating an order. Target loss receipts are awaited after source locks release.
Target invalidation, later native settlement failure or a crash may leave the
source spent without successful damage; none refunds the source or replays the
blast after restart. This is not source/target atomic success, and neither
`settle` returning `Ok(())` nor a checkpoint tuple is business-commit proof.

Previously executed server scenarios exercise shared resource and checkpoint
rules, custody and carrier-loss conservation, one propulsion-family slot (6440
or 6441; the historical selection is not identified), bomb-flight admission and
committed kamikaze damage. New `tests-services` consumers under
`services::fighters::tests::families` cover actual propulsion/defense restoration,
micro-jump displacement, web/tackle/disruption and warp admission, ECM lock loss
and expiry, capacitor drain, member weapon hits, and a bomb's real flight and
single area terminal through the public Lua bridge. These seven scenarios have
passed with a dedicated database and published fighter content; together with
the earlier committed kamikaze result they cover all thirteen carrier families.
Real-client carrier operation and the running-client Park/Destiny/Trinity model,
hardpoint and animation chain remain unverified.
POS-shield launch/ability restrictions are explicitly deferred until the real
POS-shield implementation, not satisfied by missing metadata. Standup fighter
operation is outside this carrier integration.

## NPC-kill security gain

Fast Talk changes only the positive security gain of an NPC kill. Attack
admission reads the controlling pilot's effective character attribute 359
(`securityStatusKillBonus`) once from that pilot's resident fit and freezes
it with the combat source. The accepted bounty record then freezes
`min(base rate * multiplier, 1)` from the configured NPC-kill rate. Death,
payout and a departed or changed fit never reread the skill. A source with
no player controller does not require the attribute. Unpaid kills from before
the generation cutover keep their original count and are priced with the rate
of the process that actually settles them.

## Hostile ship area projectors

The seven published ship-group 842 modules are admitted from loaded type/effect
data: ECM 27678/6513, web 40635/6476, neutralization 40636/6477, warp disruption
40696/6482, dampening 40697/6481, painting 40698/6478 and weapon disruption
40699/6479. Structure/Standup modules do not enter this catalogue.

`superWeaponMgr.ActivateSinglePointTargetedModule` uses the ordinary positional
superweapon admission and one prepaid fuel transaction. Effective fitted
`consumptionType` and `consumptionQuantity` supply that bill (the published raw
values are Heavy Water and 250 units); no second projector-specific bill exists.
The lifecycle reads effective `isPointTargeted` and
`disallowRepeatingActivation`. Empire restrictions are evaluated from the same
fit at shared superweapon validation rather than from a separate raw RPC check.
Range, safety, legality and resource refusals precede any area payload or beacon.

The client projected-sphere shape uses the frozen selected point and fitted
`doomsdayAOERange`, after `doomsdayWarningDuration`, for
`doomsdayAOEDuration`. A stationary transient effect beacon supplies the native
SDE effect GUID's target. Persistent spheres sample entrants and exits once per
destiny second; a receiver gets one ECM roll on entry, not a new roll every
sample. Neutralization is one instant signature/resistance-scaled pulse, never
a capacitor drain loop or an automatically fuelled activation.

Web, damp, paint and weapon disruption reuse the ordinary projected dogma rows,
including weapon and missile disruption domains and fitted incoming resistance
and stacking. Area projection identities include the real emitter, receiver and
effect, so one module does not move its sole projection between victims or
overwrite its tracking domain with guidance disruption. ECM uses the shared
strongest-sensor roll, lock loss and jam timers. Neutralization uses the shared
capacitor authority. The warp-disruption sphere raises the existing
interdiction field on its stationary beacon, including alignment cancellation,
warp refusal, landing interception and bubble immunity.

The firing stores only receiver IDs/membership generations and frozen operands.
Leaving a sphere, effect expiry and source retirement withdraw that emitter's
projections and ECM without clearing another source's jam. Capacitor loss is
not refunded at expiry. Timers perform no SQL; new illegal entry consequences
use the same accepted-offense worker as other area weapons. State is transient
and is not resumed after restart. Focused player-flow scenarios cover all seven
families, exit/expiry restoration, the single fitted bill and core refusals;
their execution and native client visual coverage must be reported separately.

## Further effect details

Damage, SDE modifier, family-extension and fitting-enforcement details are in
[Effect details](effects/details.md).
