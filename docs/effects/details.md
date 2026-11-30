# Effect details

## Damage and ship loss

Ordinary hits and repairs, including remote repair, repair drones and GM
commands, change shield charge, armor damage and hull damage in the system
actor's memory. Dirty persistent ships and drones are batch-checkpointed with
positions on the configured snapshot cycle (30 seconds by default), and at
docking, jump or transfer, boarding or ship swap, logoff and shutdown. Drone
condition is also saved on return to the bay. Shields recharge from the saved
timestamp. A crash can lose condition changes since the last successful save.
A ship with no condition attributes is at full health.


Each attacker's contribution records the damage actually dealt, the attacking
ship and weapon, and whether the aggression was illegal; once illegal, it stays
illegal. Activating a weapon without dealing damage gives no contribution. These
contributions live only in actor memory and are lost on restart; there is no
`game.combat_contributions` table. The attacker of the lethal hit gets the
final blow, and a missile or bomb keeps the ship and weapon it was launched
from. Killmails list the attackers within the configured window.

A lethal hit marks the ship as dying, preventing further hits while the loss is
settled. For a piloted ship, one transaction deletes the ship, its entire
active contents subtree at any depth (including items owned by other players),
the pending-reload reservations whose weapon or original source lies inside
that subtree, and the subtree's mutable attachments: fitted charges, weapon
banks, insurance contracts, blueprint state, attributes, configuration, dirt,
SKIN applications and dynamic metadata, without refunding consumed
reservations; it places the pilot in a capsule or at their home station,
records the killmail with the actual final blow, settles insurance and wallet
changes, and queues `ShipLost`, whether or not the pilot is connected.
Unpiloted ship loss uses the same whole-subtree deletion inside a transaction,
but creates no capsule, wreck, killmail, insurance payout or reward. A
killmail's victim item ID is unique. If settlement fails or its outcome is
uncertain, reconciliation checks the stored state: a confirmed rollback
restores the prior condition, while a committed loss is published or retired.
An inconclusive result remains pending for reconciliation.

This covers ordinary typed damage. Breacher pod boarding damage is flat
damage over time on the same authority (see [Breacher pods](../effects.md#breacher-pods));
its defensive module is not implemented.

## Module fuel checkpoints

Supported module cycles pay effective `consumptionType` and
`consumptionQuantity` from the resident ship. Each module rounds its positive
requirement up before checked bank aggregation. Every type in the bank must be
affordable before any stack changes. Ice products prefer the fuel bay, fuel
blocks prefer the colony-resource hold, and both fall back to cargo; other
types use cargo. Trade-reserved stacks remain excluded.

Cold ship entry seeds the eligible stack quantities and reservations once.
Cycles mutate only these quantities, mark them dirty and send ordinary item
change/removal notices. They perform no SQL, Lua or cold fitting load. A
refused bill changes no stack and the lifecycle refunds its capacitor debit.
Membership and the existing quiesce hold fence concurrent departure and manual
inventory operations.
The shared hold planner reuses item-indexed resident scratch; accepted changes
encode directly from borrowed metadata to the cycle's captured notification
sender, without an intermediate change vector or copied item metadata.

Dirty cargo joins the same system snapshot capture, transaction and exact
membership acknowledgement as condition, module heat damage and loaded charges.
An acknowledgement advances the saved baseline without clearing a newer debit.
Manual split, merge, movement, refit and other held business transactions settle
the pending bill before using durable quantities, then refresh the eligible
stacks under that same gate. Failed business operations keep their pending
debits; the existing post-commit outbox hook distinguishes committed dispatch
errors without transaction-ID tracking or business replay. Inventory reads
overlay remaining actor quantities; capacity reads settle their ship first.

Docking, system departure, boarding or ship change, logout, unload and shutdown
carry the same pending cargo through the shared condition checkpoint. Transfers
carry the effective quantities even when the prepared fit predates that final
freeze. Loss settles fuel before constructing the loot, recovery and killmail
quantities. Whole-item destruction can omit a quantity write for the rows that
its guarded subtree delete removes in that same transaction. The database
remains the only authority for item existence and ownership. A crash can lose
uncheckpointed consumption; this is the ordinary actor snapshot window, not
zero-loss persistence.

## SDE and Python modifiers

At startup, dogma loads SDE effects and modifier rows. The Python modifier
table matches the actual SDE effect names at load time, for example
`remoteWebifierFalloff`, `remoteTargetPaintFalloff`, `remoteSensorDampFalloff`
and `remoteSensorBoostFalloff`. Its rows supplement an effect only when the SDE
modifier list is empty; they are never combined with a non-empty list. The
result follows the normal indexed SDE/Fit evaluation path. Modifier data for
a later family does not implement or enable that family's activation.

## Adding a family

1. Identify its SDE effect IDs, item groups, metadata and client behaviour. Add
   named IDs and classification in the registry; maintain explicit exclusions
   until the corresponding behaviour is actually supported. Do not dispatch by
   effect-name strings or use the generic modifier path to bypass a refusal.
2. Implement the behaviour under `services/effects/` and integrate it with the
   shared lifecycle, validation, resolved metadata and exhaustive kind matches.
   Read effective attributes through Fit, schedule space work on the actor, and
   use the shared notification builders.
3. Cover registry resolution, scope/refusal boundaries and observable cycle and
   wire behaviour in the existing separate test files. Update this document
   when support changes. Protocol and gameplay changes also need real-client
   verification.

## Fitting enforcement

`services/effects/fitting.rs` owns the shared fitting, onlining, activation and
resource-cascade policy. It reads effective values through `Fit` and its
modifier table rather than calculating a separate set of fitting attributes.
Structural fitting checks include hull and rack restrictions, slot occupancy,
skills, turret and launcher hardpoints, rig size and calibration, and fitted
group and type limits. CPU and power-grid availability are checked when a
module is brought online, not merely when it is fitted.

`services/effects/online.rs` owns the guarded online-state mutation. It queues
effect and attribute notifications and any weapon-bank changes in the outbox,
which dispatches after the transaction commits. Reconciliation reloads Fit
after each module is offlined. It chooses the resource with the worst load-to-output
ratio, choosing CPU on a tie; among online modules consuming that resource it
chooses ordinary modules before service modules, then highest resource usage,
then highest item ID. A legal load requires no state writes or notification
pushes.

The policy is invoked by fitting and unfitting, online changes, ship load,
boarding and character selection, GM fitting and dogma overrides, and skill loss.
Where the client presents a fitting warning only as a UI label rather than a
catalogue error, the server uses a localized `CustomNotify` fallback. This
description does not claim real-client verification.
