# Sovereignty upgrade layouts

## One content package and one space engine

`lua/content/exploration_dungeons/upgrade_layouts.json` contains original layout
policy, not a captured dungeon table. At exploration-package publication the
existing compiler resolves its family rules against the loaded SDE dungeon names,
archetypes, factions, inventory types and NPC groups. It materializes ordinary
`Definitions.sites` entries, then runs the existing geometry/type/wave validator.
The sovereignty package separately checks the complete normal and escalation
candidate closure. A missing mineral, NPC cohort, special reward or candidate
layout fails publication; it is not replaced by another same-archetype dungeon.
Unrelated exploration still requires the deployed immutable layout dataset.

The generated sites are retained in the existing exploration package. Its package
version includes the original policy digest; old retained packages are not
regenerated against a newer SDE. A site continues to use its existing
`content_version`. There is no second registry, runtime name lookup, SQL catalogue,
Lua tick, NPC implementation, mining engine or hacking engine.

The compiler reuses `existing_server.json` for faction NPC prefixes, class cohorts,
ordinary loot groups and values. All newly authored quantities and geometry live
in `upgrade_layouts.json`, with no configuration/environment overrides. The
existing distribution, room bounds, actor spawn-group progression, resource-field
materializer and container lifecycle execute the result. Upgrade clocks, security
brackets, slot counts, placement clearance and escalation decisions belong to the
sovereignty site producer, not these layout rules.

## Family coverage

| Family | Concrete layout |
| --- | --- |
| Minor and major threat arrays | Each selected Angel, Blood, Guristas, Sansha, Serpentis or drone anomaly receives the faction's real resolved NPC cohort and sequential clear-triggered waves. Public subtype names determine the authored class rank. Hidden, Forsaken and Forlorn variants add one, two and three waves respectively. Ungated anomalies use one ordinary room, not a fabricated acceleration gate. |
| Tritanium prospecting | Small, medium/plain and large Veldspar deposits contain Veldspar resources. |
| Pyerite prospecting | The three Mordunium deposit sizes contain Mordunium. |
| Mexallon prospecting | The three Kylixium deposit sizes contain Kylixium. |
| Isogen prospecting | The three Griemeer deposit sizes contain Griemeer. |
| Nocxium prospecting | The three Nocxite deposit sizes contain Nocxite. |
| Zydrine prospecting | The three Hezorime deposit sizes contain Hezorime. |
| Megacyte prospecting | The three Ueganite deposit sizes contain Ueganite. |
| Mercoxit extras | Average, large and enormous deposits contain Mercoxit; guaranteed/chance slots and their distinct published clocks remain in the upgrade policy. |
| Mining escalation | An independently sourced, non-chaining extra matching Large Deposit uses the same real null-security mineral layout for 24 hours. This is original extra-resource policy, not a claimed retail escalation chain. |
| Detector data | Detected Central faction sites receive four analyzer-compatible containers. Drone data sites have exactly F/N/B role containers; only successful hacking of F completes the site. |
| Detector relic | Detected Ruined faction/drone sites receive real archaeology-compatible containers and relic loot. The first successful container completes the signature, without immediately deleting earned loot. |
| Data escalation | Archive Hub / Neural Processing Hub metadata references bind original Interrupted Expedition layouts: three Expedition Research Caches and four Expedition Secure Supplies; data analyzer, no NPCs. |
| Relic escalation | Colonial / Hive Remnants metadata references bind original Emergent Ruins layouts: three Proven Remnants and four Unfit Remnants; relic analyzer, no NPCs. |
| Drone data escalation | Real Derelict Research Complex DG006 / DG036 references retain native archetype 31 but use data containers, not ore. Each has three keyed containers, non-destructive failed hacking with weak-drone responses, finite Augmented copies and no onward escalation. |

Counts are resolved from the deployed SDE rather than a committed client ID list.
Trailing metadata whitespace is not a new dungeon name. Multiple legitimate SDE
IDs for one public name remain usable candidates, including both plain Veldspar
deposit references. The selector never invents dungeon or localization IDs.

The enhanced Blood Raider Den, Rally Point and Hub metadata names include
`Blood Raider`, unlike the base `Blood` names. Their `Raider Hidden`,
`Raider Forsaken` and `Raider Forlorn` suffixes use the existing one/two/three
extra-wave modifiers after faction-prefix resolution. This spelling correction
does not substitute another subtype or change ranks, wave counts or NPC cohorts.

## Public facts versus original authoring

Public sources:

- [Sovereignty updates: transition and upgrades](https://www.eveonline.com/news/view/sovereignty-updates-transition-and-upgrades): mineral-to-ore families.
- [Relic and data sites](https://wiki.eveuniversity.org/Relic_and_data_sites) and
  [site list](https://wiki.eveuniversity.org/List_of_data_and_relic_sites): detected naming and analyzer families.
- [Interrupted Expedition](https://wiki.eveuniversity.org/Interrupted_Expedition): seven containers, their types, analyzer, absence of defenders and notable blueprint-copy candidates.
- [Emergent Ruins](https://wiki.eveuniversity.org/Emergent_Ruins): seven containers, their types, analyzer, absence of defenders, salvage, Atavum and survey databases.
- [Veiled Asteroid Field](https://wiki.eveuniversity.org/Veiled_Asteroid_Field): its low-security occurrence and actual ore families.

SDE metadata names are necessary references, not proof that private retail room
geometry has been recovered. New sovereignty-null selection does **not** use
Shrouded or Veiled Asteroid Field: Veiled is publicly a low-security escalation,
and a sovereignty-null chain for Shrouded was not established. Their already
retained layouts are not rewritten or deleted. New extra mining sites use the
existing matching Large Deposit references under explicit original policy.

The original geometry policy uses NPC distances 15-45 km; resource distances
10-60 km with vertical scale 0.15 and radii 200-1500 m; container distances
5-25 km with vertical scale 0.15. Small, medium, large and enormous resource
batches contain 12/20/32/40 rocks, each with 10,000/25,000/50,000/75,000 m³.
Base combat ranks use 2/3/3/4/5 waves of the existing faction class cohorts.
Normal pirate detectors use four containers. These values, subtype difficulty
mapping, relative object positions, ordinary loot budgets and reward weights are
versioned original policy, not retail probability or geometry claims. Bounds are
expanded by the existing compiler using actual object/NPC radii.

## Keyed drone completion, failures and loot

Container success predicates are explicit: old packages default to all
containers, ordinary detected relic sites complete on any successful hack, and
detected drone data sites complete only on the F object key. The three F/N/B
roles use real data-analyzer-compatible Logic Hub, Telemetry Array and Neuro Cache
types; original labels live only in `messages.lua`. The generic Rogue Drone
Container lacks an analyzer requirement and is not falsely declared compatible.

Each keyed container is one retained object with one materialized copy. Actual
container IDs are persisted in that same room/object order. The materializer's
single `container_object` projection is shared by completion, failure and cold
restoration; authored keys are validated as unique, existing container objects.
Destroyed containers retain their identity slot, so subsequent mappings cannot
shift after a loss.

Detected drone data failures request the existing weak-frigate response wave.
The second failure destroys that can and its associated response NPCs. Ordinary
pirate containers also use the public twice-failure destruction rule, without an
NPC response. DG006 and DG036 never destroy their cans on failed hacks, and do not
escalate further. Runtime failure counters and response ownership use the existing
site persistence and NPC lifecycle, rather than a second encounter engine.

Object-level loot overrides use the same loot materializer. F has no ordinary
valuable pool: it can instead contain a finite Integrated copy or a low-tier
filament. N/B use the actual Rogue Drone Components group. Normal detected
Integrated copies have one run as conservative original policy, not the legacy
non-detected site's published run count. Blueprint race restrictions use the eight
public drone-region references, validated against SDE region membership and
matched to the actual site's region.

The [DG006 public description](https://wiki.eveuniversity.org/Derelict_Research_Complex_DG006)
documents three cans, weak rats, non-destructive failure and Augmented copies with
30/60/120 runs; it does not establish each type's exact run mapping. This server
therefore explicitly binds `'Augmented' Hobgoblin Blueprint` to 120,
`'Augmented' Hammerhead Blueprint` to 60, and `'Augmented' Ogre Blueprint` to 30
as original light/medium/heavy policy, ME0/TE0. It never randomly combines every
type with every run count. The original per-container blueprint chances are 0.1
for normal drone data and 0.5 for these higher-value Derelict sites; failure
response size is one existing faction frigate. These private values are not
presented as recovered retail probabilities.


## Special rewards are finite assets

Each escalation container has an independently authored 0.1 chance of at most one
additional special reward, equal weight among that family's candidates. Special
candidates are excluded from the ordinary price/group pool, preventing a second
uncontrolled award from that path. Other ordinary loot still uses the existing
family's pool and valuation implementation.

Data special candidates are the Xarasier Medium Micro Jump Drive Blueprint,
Triplot Scan Acquisition Array Blueprint, and all six Alpha/Beta/Gamma/Delta/
Epsilon/Omega members of both Low-grade and Mid-grade Wedge Blueprint families
(14 copy candidates). They are **blueprint copies**, each with one remaining run,
material efficiency zero and time efficiency zero. The public source establishes
copy candidates, not these private run counts or drop weights; those are explicit
original policy. Both data and relic pools additionally include Meta-Molecular
Combiner and Isotropic Deposition Guide, rare escalation drops documented in
[23.01 patch notes](https://www.eveonline.com/news/view/patch-notes-version-23-01).
Relic specials also include Atavum and Triglavian Survey Database but do not
inherit the data blueprint pool. Thus data has 16 equally weighted choices and
relic has four; a material reward has quantity one.

Special chance and choice use separate draw domains of the existing layout hash,
bound to durable site ID, retained room/object IDs and copy ordinal. Ordinary
loot retains its existing sampler. The materializer samples before its one
transaction and persists the container, its items and each copy's blueprint state
together through the shared industry DAO. Transaction retry reuses the sampled
objects. Failure, restart before materialization, failed hacks and reopening a
committed container cannot reroll the same special identity. Moving a copy uses
the existing inventory path and retains its item identity and finite runs.

## Focused checks for the verification owner

No commands are implied to have passed by this guide. Run the two compiler tests
in `lua::content::exploration_dungeons::tests` with `tests-lua`: full synthetic-SDE
family compilation/retained round trip, and missing-promised-mineral rejection.
The synthetic SDE uses the shared `infinity_sde::testing` fixture and production
constructors; no captured dungeon/type table is a test fixture.

The upgrade site's shared scene additionally mounts
`services/exploration/upgrades/tests/loot.rs`: a legitimately allocated site
identity whose stable draw hits the unchanged production 0.1 special probability
is materialized by the real engine, the last container completes,
its bound inventory remains accessible, and the player takes its generated copy.
The assertions check singleton/copy status and remaining runs before and after
pickup. The owning site scene also verifies generation replacement. Production
probabilities are not changed for that test. Native-client scanning, rendering,
hacking UI and actual resource/NPC balance remain separate scene verification.
