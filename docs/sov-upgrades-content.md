# Sovereignty upgrade content

## Authority and package identity

The `sov_upgrades` package is version `2026.11-public-1`. Its original JSON and
closed Lua policy live under `crates/space-sim/lua/content/sov_upgrades/`.
The shared Registry resolves references once, publishes an immutable typed
projection and retains the authenticated source, registration, JSON, compiled
values, compiler identity and activation history. The version in an installed
Hub is the exact retained package key, not an alias for whichever package is
current. No Config or environment variable overrides these terms.

An explicit ProcessConfiguration first settles the old retained terms, then
adopts the admitted current package for that Hub. Existing paid startup state is
not charged again solely for this cutover. Get, Add and external resource
reconciliation do not silently reprice a Hub; instance responses always embed
definitions from the returned state's actual retained version.

Rust owns identity, live organization/ACL checks, item custody, exact fuel debt,
priority allocation, transactions, jobs and space consumers. Lua/JSON owns the
catalogue, costs, effect operands, selectors and explicitly authored spawn policy.
There is no second catalogue, ownership record, combat engine or inventory model.
The candidate generation must include playable layouts for every resolved site
and escalation, including references used by retained upgrade packages. Missing
references reject publication rather than filtering away a published family.

## Public sources and version precedence

* [Legion expansion notes](https://www.eveonline.com/news/view/legion-expansion-notes):
  exploration, conversion and four stability generators; the three official cost
  images; removal of the maximum-potential-power installation restriction.
* [23.01 patch notes](https://www.eveonline.com/news/view/patch-notes-version-23-01):
  conversion serves lower priority locally, first-spawn timing, and the current
  Mercoxit intervals. The June 24 changes supersede older Mercoxit intervals.
* [22.02 patch notes](https://www.eveonline.com/news/view/patch-notes-version-22-02):
  tier-three mining, guaranteed versus chance Mercoxit, and May 14 player-caused
  OFFLINE versus external LOW/startup treatment.
* [24.01 patch notes](https://www.eveonline.com/news/view/patch-notes-version-24-01):
  subsequent fuel-display corrections are not a new server fuel formula.
* [Sovereignty updates](https://www.eveonline.com/news/view/sovereignty-updates-transition-and-upgrades):
  ore/mineral families and original combat/site behavior. Its older costs are
  not used in place of subsequently published costs.
* [EVE University: Sovereignty](https://wiki.eveuniversity.org/Sovereignty):
  the complete public 44-entry cost/startup catalogue and five-band combat
  counts, including the distinct Rogue Drone tables. The cost table identifies
  its public September 2026 SDE basis. Obvious name/decimal typographical errors
  in the prose tables are not treated as new dungeon references.
* [Asteroids and ore](https://wiki.eveuniversity.org/Asteroids_and_ore): seven
  mineral families, tier-two 4h20m and tier-three 10h ore-site intervals. Its
  older 8h/12h Mercoxit entries do not override the later official patch.
* [Relic and data sites](https://wiki.eveuniversity.org/Relic_and_data_sites),
  [site names](https://wiki.eveuniversity.org/List_of_data_and_relic_sites),
  [Interrupted Expedition](https://wiki.eveuniversity.org/Interrupted_Expedition)
  and [Emergent Ruins](https://wiki.eveuniversity.org/Emergent_Ruins): Detected
  names, regional factions, escalation behavior, container families and public
  reward possibilities. Necessary native metadata reference labels can differ
  from the public encounter display name; they are resolved from loaded SDE,
  not a copied client dungeon-ID table.
* [Public ESI factions](https://esi.evetech.net/latest/universe/factions/?datasource=tranquility)
  and each of the eight public region endpoints cited in the JSON establish
  the public Rogue Drone organization and region identities. Organization
  faction IDs are not native dungeon faction codes: the compiler derives and
  validates one native faction from the explicitly named drone candidate set.
  The authored combat selector is symbolic `drone`, never an organization-ID
  cast. Region references are validated against loaded immutable SDE.

Only public facts and explicitly original server policy are authored here.
Published type/dungeon IDs, localization, NPC types and item attributes remain
references into loaded static data, not copied client tables.

## Catalogue coverage

The arrays below show tiers 1/2/3 respectively. A dash means no fuel.
Fuel entries show hourly consumption followed by startup units.

| Family | Entries | Power required | Workforce required | Fuel | Actual effect contract |
|---|---:|---|---|---|---|
| Minor Threat Detection | 3 | 200/500/700 | 1800/3800/5400 | None | Refuge through Rally Point variants; all five security bands and separate pirate/drone counts |
| Major Threat Detection | 3 | 400/900/1300 | 2700/5400/7300 | None | Hub through Forsaken Sanctum variants; all five security bands and separate pirate/drone counts |
| Mineral prospecting | 21 | 450/1220/1800 | 6400/12700/18100 | None | Small/medium/large deposits for each of seven minerals, plus tier-specific Mercoxit and completion escalation |
| Exploration Detector | 3 | 400/850/1300 | 4000/8000/12000 | None | Detected data and relic signatures, regional pirate/drone candidates, 0-5 jumps and real completion escalation |
| Stability generators | 4 | 200 each | 2700 each | Gas 7/h; 62000 startup | Real resident and entering ship dogma, local repairs, dscan, warp and overload benefits |
| Power Monitoring Division | 3 | 0 | 2500/10000/25000 | Ice 8/25/42 per hour; 1770/4425/7075 startup | Produce 200/500/1000 power for lower-priority local entries only |
| Workforce Mecha-Tooling | 3 | 200/500/800 | 0 | Ice 8/25/42 per hour; 1770/4425/7075 startup | Produce 5000/10000/15000 workforce for lower-priority local entries only |
| Supercapital Construction Facilities | 1 | 1750 | 17500 | Ice 90/h; 5305 startup | Actual facility qualification; does not enable deployment of otherwise unsupported Upwell structures |
| Advanced Logistics Network | 1 | 500 | 18100 | Ice 25/h; 1770 startup | Actual facility qualification; Upwell deployment remains unavailable |
| Cynosural Suppression | 1 | 250 | 4500 | Gas 205/h; 82600 startup | Actual facility qualification; Upwell deployment remains unavailable |
| Cynosural Navigation | 1 | 250 | 1500 | Gas 205/h; 62000 startup | Actual facility qualification; Upwell deployment remains unavailable |

The seven prospecting minerals are Tritanium, Pyerite, Mexallon, Isogen, Nocxium,
Zydrine and Megacyte. Their characteristic deposits are respectively Veldspar,
Mordunium, Kylixium, Griemeer, Nocxite, Hezorime and Ueganite. Real layouts contain
mineable resources of the selected family, not an arbitrary generic ore site.
See [upgrade layouts](sov-upgrades-layouts.md) for authored room/resource and
special-loot details and the boundary between public facts and reconstructed
private geometry.

Dungeon references are finite names, not a faction-prefix Cartesian product.
The enhanced Blood Raider Den, Rally Point and Hub variants use the explicit
`Blood Raider Hidden`, `Blood Raider Forsaken` and `Blood Raider Forlorn`
names; the ordinary `Blood Den`, `Blood Rally Point` and `Blood Hub` names
remain unchanged. These are the same authored targets and security-band slots,
not substitutions with lower-ranked sites or another faction.
Tier-two mineral deposits use their plain `Veldspar Deposit` through
`Ueganite Deposit` names rather than nonexistent `Medium`-prefixed aliases.
Removing those unmatched aliases changes neither the actual sorted candidate
IDs nor their selection weights: the resolver selects each real dungeon once
and deduplicates IDs, not once per matching name. No slot count, probability,
timer or economic value changes with these spelling corrections.

Official 23.01 also adds Meta-Molecular Combiners and Isotropic Deposition Guides
as rare rewards in the upgrade-only data/relic escalations. The layout package
resolves the corresponding singular SDE type names, not client-derived IDs.
Its original sampling rule is a 0.1 special-roll chance per real container,
at most one item, with equal weight among 16 data candidates (14 blueprints
and those two materials) or four relic candidates (Atavum, Triglavian Survey
Database and those two materials). Public candidate membership is not a claim
that these private probabilities or weights match retail.

### Stability operands and units

* Electric: capacitor recharge **rate** ×1.25, targeting range ×1.25 and dscan
  range ×1.25. Recharge duration therefore uses ×0.8, not ×0.75. This is the
  explicit server interpretation of the public rate wording; the public item
  dogma exposes its distribution identity, not a separate numerical recharge
  operand. It is not claimed as a recovered private distribution formula.
* Exotic: scan resolution ×1.25 and final warp speed +2 AU/s. The latter is a
  dedicated typed target normalized by the fully evaluated base warp speed;
  simply adding two to an arbitrary warp multiplier would be incorrect.
* Gamma: shield capacity ×1.05, local shield booster amount ×1.05 and capacitor
  capacity ×1.10.
* Plasma: armor HP ×1.05, local armor repair amount ×1.05 and overload benefits
  +10%, measured about each modifier operation's neutral value. It does not
  multiply heat damage or every module attribute indiscriminately.

All four use the same committed system source. Actual ONLINE state, not the
configured toggle, determines source membership. Fit replacement, entry, exit,
ownership withdrawal and cold recovery use the same actor/evaluator path.

## Original private spawn policy

Public materials do not publish complete server geometry, selection weights or
escalation probabilities. This package explicitly supplies those missing terms:

| Term | Authored value | Public constraint preserved |
|---|---|---|
| Optional Mercoxit roll | 0.5 per eligible clock attempt | Tier one has none; guaranteed slots always use probability 1 |
| Mining and exploration completion escalation | 0.05 per real completed source site | No timer-only completion, replay reward or chained escalation reroll |
| Detector data/relic slots | 1+1, 2+2, 3+3 | Both families present, higher tiers have more sites |
| Detector interval | 3600/2700/1800 seconds | Higher tiers respawn faster |
| Location | 0-5 legal stargate jumps; stable seeded placement 1e9-1e11 m beyond a selected planet surface | Loaded-map exclusions and existing collision clearance remain mandatory |
| Candidate weighting | Stable source/slot/ordinal selection among eligible real templates | Native faction/security references and selected mineral are not replaced by generic archetypes |
| Ordinary combat/mining site lifetime | 86400 seconds | Original bounded lifetime, not a claimed retail normal-anomaly timeout |
| Detected signature scan ease | 0.5; explicit native difficulty 4 override 0.4 | Original server III/IV scanning interpretation; unknown metadata does not manufacture a published label |
| Exploration site and escalation lifetime | 86400 seconds | Original finite authored lifetime; existing dungeon completion and safe-linger cleanup still apply |
| Mining escalation lifetime | 86400 seconds | Official 23.01 extends level-two/three upgrade escalations from 6h to 24h; do not restore the older 6h value from the wiki |

Normal combat first-spawn/earliest-generation interval is 12 minutes; tier-one
mining uses one hour. The official rule allows immediate replacement when the
old site had already existed for the interval: the boundary is the later of
actual clearance and old spawn time plus interval, not always clearance plus a
fresh interval. Tier-two ore uses 15600 seconds and tier-three ore 36000 seconds.
Tier-two optional Average Mercoxit uses 9300 seconds and guaranteed Large uses
40200 seconds. Tier-three optional Large uses 14400 seconds and guaranteed
Enormous uses 69000 seconds.

The JSON `site_policy` owns these shared terms once. Compilation expands them
into each typed selection, including the nested escalation lifetime, so runtime
spawning and durable expiry jobs use the retained package rather than gameplay
defaults from Config. The ease override keys refer to the selected dungeon's
real numeric metadata; no localized display-name or client-table inference is
used to invent a difficulty grade.

Clocks retain source Hub, ownership epoch, upgrade/effect/slot, eligibility,
spawn/deadline, ordinal and real site identity. Reprioritizing or toggling does
not erase clocks or reroll eligibility. Restart does not accumulate repeated
unvisited-site rewards. Existing site content versions remain pinned; bad
reloads do not replace a complete previous generation.

### Current Detected completion and escalation policy

The selected native inventory includes 56 ordinary Detected layouts, 12
existing data/relic escalation layouts and the two existing Derelict Research
Complex DG006/DG036 identities. This is a finite reference set, not permission
to import unrelated sites mentioned by newer web pages.

Ordinary Detected relic sites complete on the first successful container hack,
not after hacking every container. Drone Detected data sites have three
explicit F/N/B object roles: successfully hacking F completes the site.
Ordinary pirate Detected data retains all-container completion. Real failed
hacks, durable per-container attempts, twice-failure container destruction,
drone failure waves and same-container NPC cleanup belong to the shared
hacking/dungeon consumers; these public predicates are not private-geometry
substitutions.

Drone data candidate eligibility is tied to the Hub's source region: DM to
Kalevala Expanse/The Spire, DC to Malpais/Oasa, DG to Etherium Reach/Perrigen
Falls, and DA to Outer Passage/Cobalt Edge. The compiler resolves public
candidate names and stores candidate-to-region references. Crossing a regional
border within the legal five-jump radius does not select a different source
faction. The shared layout reward references use the same eight-region set.

The default data escalation pool retains the matching Archive Hub or Neural
Processing Hub. Explicit compiled source routes add DG006 only for Detected
DG003/DG018. DG027 can additionally lead to DG036: that entrance and equal
weighting are original server policy, not a recovered retail source table.
The DG006 public page supplies the known DG003/DG018 entrance and finite
Augmented blueprint-run possibilities. Both Derelict candidates are typed data
signatures despite their native archetype; other native archetypes are not
globally reinterpreted. Auxiliary sites cannot chain further escalations.

All extra sites here use this server's real public signature, probe, scan,
warp, dungeon and hacking consumers. This R4 reachable-signature design is
not a claim that a retail personal expedition journal/access protocol has
been verified.

Mining completion's 0.05 roll produces an additional existing Large Deposit
of the selected mineral family, with a 24-hour lifetime, independently of the
ordinary slot. It is original extra-ore policy, not a claimed retail escalation
layout. New policy does not select Shrouded or Veiled fields in sovereignty
nullsec; retained historic packages are not rewritten. Durable auxiliary-source
identity, not candidate dungeon ID, prevents chaining when an extra Large
Deposit shares a template with ordinary tier-three mining.


## Gateway and fuel projection

Exactly four upgrade requests are implemented: GetDefinitions, GetHubUpgrades,
ProcessConfiguration and Uninstall. Exactly two fuel requests are implemented:
Get and Add. Configuration preserves input priority order, new installations
consume real items, and uninstall destroys installed items rather than returning
them. Shared fuel services also own the three fuel-ACL `sovMgr` methods; the Lua
host captures identity and arguments before dispatch and submits one operation.

Configured and Simulated upgrade notices use the same ordered encoder as reads.
ResourcesSimulatedNotice uses the same resource-field encoder as GetResources;
allocated quantities come from the committed allocation row. No unconsumed
UninstalledNotice producer is invented. All notices are queued after the
transaction has validated recipients and sent only after commit.

Fuel balances retain their exact fixed-point debt through repeated Get and Add.
The client accepts integer amounts and a single shared `last_updated`, so it
cannot express different hidden fractional phases. For example, fuel A with
0.9 units of debt and fuel B with 0.1 units of debt at snapshot T show the same
integer/time representation, although A loses its next unit 0.1 unit-time later
and B 0.9 unit-time later. The continuous phase error is strictly less than one
unit, but integer displays can differ by exactly one after a hidden boundary:
with 0.9 debt and 0.2 unit-time elapsed, the client can show 10 while the server
holds 9. Server depletion, startup costs, LOW transitions and recovery use the
persisted debt; it is never discarded to match the UI. No unknown protobuf field
is added. Wide server values that cannot fit a declared wire field are refused,
not truncated.

## Verification boundaries

Source tests cover shipped JSON/Lua compilation and retained prices, ordered
nested response/notice encoding and fuel field widths, and a dedicated-SDE
catalogue-to-real-actor/evaluator scenario for all four stability generators.
The real player-flow test owns gateway/Outbox captures for the original-client
probe. These are test entry points, not a claim that tests, startup, database or
a graphical client were executed while authoring this package.
