# Remote service coverage

This document lists client remote-service calls the server answers specially or intentionally leaves unhandled, grouped by feature: handled, fixed, retail, deferred-no-handler, or out of scope. Rows are added as calls are dealt with. A call not listed is answered by its feature module or logged as unhandled.

## Status definitions

- **handled**: A real implementation handles the method.
- **fixed**: A constant compatibility answer is provided for an unmodelled feature; this does not mean the feature is fully supported.
- **retail**: A static retail capture provides the answer.
- **deferred-no-handler**: The feature is deferred, not out of scope; a documented outer client gate closes the normal path, so no handler is provided and forced calls remain unhandled.
- **out-of-scope**: The feature is unavailable.

## Ordinary mobile components

The following additions describe source handlers, not an executed native-client
or live-network run.

| service | method | status | source contract |
|---|---|---|---|
| `beyonce` | `CallComponentFromClient(itemID, "microJumpDriver", "StartMicroJumpDriveForShip")` | handled | Bound current ship starts the actual active deployment's actor-owned spool after range, mass, scramble and movement admission |
| `scanMgr` | `ConeScan(angle, range, x, y, z)` | handled | Existing directional result is filtered by active scan-inhibitor coverage; inhibitor bodies remain visible |

Micro-jump presentation uses `OnSlimItemChange` with
`component_microJumpDriver = startTime` (FILETIME) or `None`. Completion,
departure and deployment terminals use the same spool generation; a stale
completion cannot move a replacement ship. Combat-probe results apply the
same scan-inhibitor query rather than a separate RPC or visibility registry.
Observatories introduce no client activation RPC: their component cadence
uses actor timers and the ordinary module-cloak stop notifications.

The prepared original-client consumers keep native marshal/getter evidence
separate from genuine live-cache execution. Full settings, uicore, Trinity,
selected-session identity and initialized real services are required before
UI-dependent modules are imported; missing dependencies are blocked rather
than replaced with stand-ins. Root-dispatch marshal evidence is not TCP
framing, live transport or rendered-scene evidence.
The micro-jump source capture retains all original Destiny payloads across the
spool and relocation window as an explicitly labeled outgoing stream, not a
synthetic single notification. The consumer decodes every envelope, preserves
stamp order and compares the complete flattened event sequence with a
pre-action oracle for spool slim, engage FX, relocation, cleared slim and stop
FX. Additional events are not silently discarded. Genuine full-batch replay
uses the original ballpark history consumer; successful history admission alone
does not establish that native Destiny physics or rendering applied the batch.

## Personal mercenary dens

These exact public gateway requests require an authenticated online character.
The owner response is private: both a missing den and another character's den
return 404. Administrative modifications require GM authority; ordinary
characters receive 403. The two administrative operations settle existing
economy boundaries before applying the requested level.

| service | method | status | answer |
|---|---|---|---|
| `eve_public.sovereignty.mercenaryden.api` | `GetAsOwnerRequest` | handled | Personal den attributes, enabled and extraction flags, skyhook owner, complete evolution and infomorph definitions and state |
| `eve_public.sovereignty.mercenaryden.api` | `GetAllOwnedRequest` | handled | Repeated sequential den IDs |
| `eve_public.sovereignty.mercenaryden.api` | `GetMaximumForCharacterRequest` | handled | Current and absolute personal maxima |
| `eve_public.sovereignty.mercenaryden.api.admin` | `ModifyAnarchyLevelRequest` | handled | Authorized updated evolution simulation |
| `eve_public.sovereignty.mercenaryden.api.admin` | `ModifyDevelopmentLevelRequest` | handled | Authorized updated evolution simulation |

`EvolutionStateChangedNotice` carries the den identity and simulation;
`DefinitionsUpdatedNotice` carries the identity and both evolution and
infomorph definitions. Stage values are protobuf enums 1-5, with 0 reserved for
unspecified; the internal stage indices are 0-4. Owner projections include
the separate development and anarchy paused or simulated times and the
infomorph count and last generation tick. Workforce consumption is an absolute
quantity, not the policy percentage.

Deployment uses the real `ship.Drop` path. The registration marshal events are
`OnMercenaryDenRegistrationSuccess`, `OnMercenaryDenRegistrationInvalid` and
`OnMyMercenaryDenRemoved`, each carrying the actual `(notifyMsg, notifyArgs)`
tuple. Space publication uses ordinary AddBalls, slim changes and RemoveBalls;
`component_activate` and `component_reinforce` are `(bool, timestamp)` tuples,
with FILETIME timestamps or `None`. The owner extracts stock through
`CallComponentFromClient(denID, mercenaryDen, "ExtractInfomorphsToShip",
flagID, quantity)`, which returns the actual transferred integer quantity.
Eligibility, physical inventory conservation and dependency policy are
described in [sovereignty infrastructure](sovereignty.md#personal-mercenary-dens).

Mercenary tactical operations are a separate, in-progress source contract;
the following requests and notices are not yet claimed as verified handlers.
All four activity requests require the authenticated owner:

| request | intended response |
|---|---|
| `GetAllRequest` | Owner's activities |
| `GetForMercenaryDenRequest` | Den activities and actual `next_generation_at` |
| `StartRequest` | Complete frozen attributes; the client retains the requested activity ID |
| `GetCapacityRequest` | Activity capacity |

Unknown and non-owned private activities or dens return 404, a duplicate Start
returns 409, and invalid Start admission returns 403. Successful Start uses
the activity UUID as the external dungeon instance identity, rather than a
separate UUID or the template's numeric dungeon ID.

The four intended owner lifecycle notices are `Added`, `Started`, `Completed`
and `Removed`. Added and Started carry the UUID and full activity; Added also
carries the solar system. Completed carries the den, UUID and actual economic
deltas; Removed carries the den and UUID. `ExpiryChanged` is defined for the
internal administrative `ModifyExpiryRequest`, not a public activity request;
this server does not expose that internal operation or add a GM command for it.
The intended maximum-development reward reports the full 350 infomorphs even
when it takes den stock above the passive-production cap. The client clips its
cargo progress display, uses actual stock as the extraction form maximum and
refreshes `GetAsOwner` on completion.
`MercDenNewMTO` is client-local and must not
be emitted a second time by the server. Dungeon entering, values, completion
and exiting notices describe actual instance state; client-local entered and
exited signals are not duplicate server events. The four templates' objective
51 and chain 88 have no message triggers or consumers, so no
`OnDungeonMessage` is emitted. `primary_targets` is the deduplicated list of
type IDs for NPCs alive in the current wave, not item IDs or a fixed boss type.

The original controller may not refresh for a pause/time-only
change because its simulation equality compares levels and stages; no level
change is fabricated to force a refresh.

## Ordinary Abyss

These exact calls use the `abyssal` content policy and typed server-owned
invocations in `crates/space-sim/src/lua/host/client/abyssal.rs`.
The movement methods return `None` on success and use the client's
`AbyssError` / `errors` refusal shape.

| service | method | status | answer |
|---|---|---|---|
| `abyssalMgr` | `AbyssalEntranceDeployment(item_id, game_mode_id)` | handled | Validate hull, keys and admission; deploy the frozen three-room run |
| `abyssalMgr` | `AbyssalEntranceGateActivation(gate_id)` | handled | Admit a frozen eligible co-op member while the entrance remains open |
| `abyssalMgr` | `AbyssalGateActivation(gate_id)` | handled | Transfer an admitted member after required NPC deaths |
| `abyssalMgr` | `AbyssalEndGateActivation(gate_id)` | handled | Return from the third room and emit that member's completion once |
| `abyssalMgr` | `ClientIsReady()` | handled | Republish current live membership without consuming keys or resetting time |
| `abyssal_content_manager` | `generate_abyss_npc_spawn_report(tier, spawnTableID, repetitions)` | handled | GM/QA-only diagnostic from the compiled generator |

The report accepts repetitions 1, 5, 10, 20 or 50 and returns budget, spent and
remaining points, fleet and behavior identities, tags and per-type quantities,
costs and weights. It does not write gameplay rows, lease rooms or spawn actors.
No generic aliases or additional public Abyss methods are claimed.

## Legacy task tracker

`monolithTaskTrackerMgr` is handled by `services/legacy_achievements`, independently
of the UUID gateway achievements and their rewards. `HasEverWarped` reads a durable
marker from a genuine successful warp terminal retained by the existing space
checkpoint/boundary flush, then applied with its durable progress receipt.
A queued, refused or cancelled warp does not set it. A process crash before the
retained fact is checkpointed can lose that unjournalled completion.

`GetCompletedAchievementsAndClientEventCount` returns integer achievement IDs
mapped to their immutable first-completion FILETIME and client-event cumulative
counters. `UpdateClientAchievmentsAndCounters` merges cumulative client snapshots
with `GREATEST`; replay and lower snapshots never subtract or duplicate progress.
Only event names referenced by client-owned definitions are accepted. A submitted
`completedDict` supplies a timestamp hint only after the compiled conditions are
actually fulfilled; it cannot complete a server-owned task or grant any reward.
Server counters consume authoritative committed facts through the existing durable
progress registry. Conditions are compiled once into the static data projection;
no request executes Lua. No legacy-to-UUID bridge is provided.
Disabled definitions remain readable and their client counters can be retained,
but only enabled definitions can complete. Missing statistics fail a condition;
an empty condition list is a vacuously fulfilled AND, matching the client.
The deprecated, disabled `totalMinedSpecific` statistic has no native selector and
is not inferred from generic ore. Site entry is the authoritative distributed-site
arrival fact, never a generic warp-arrival notification.


## Competitive tournaments

Competitive tournament gameplay is deferred. The empty catalogue prevents a
tournament selection, so match and detail queries are not reached normally.
Ship-list queries require a ban notification, which the server does not send.
Forced calls to those methods remain unhandled.

| service | method | status | handler | answer |
|---|---|---|---|---|
| tourneyMgr | GetTourneySetup | fixed | `crates/space-sim/src/services/fixed.rs` | Tuple of empty tournament and system dictionaries and an empty active-system list |
| tourneyMgr | GetPotentialMatches | deferred-no-handler | no handler | Unhandled; no tournament selection |
| tourneyMgr | GetAllCurrentSeriesMatchDetails | deferred-no-handler | no handler | Unhandled; no tournament selection |
| tourneyMgr | QueryTournamentDetails | deferred-no-handler | no handler | Unhandled; no tournament selection |
| tourneyMgr | QueryShipList | deferred-no-handler | no handler | Unhandled; no ban notification |

## Brawl compatibility

Full brawl gameplay remains deferred: no matches or instances are created.
Actions receive a CustomNotify refusal. Recovery returns None and sends only the
requester an OUTSIDE status, not fabricated character data; this legacy status
notification does not reset the gateway controller.

| service | method | status | handler | answer |
|---|---|---|---|---|
| brawlMgr | CancelMatch | fixed | `crates/space-sim/src/services/brawl/brawl_mgr.rs` | CustomNotify refusal |
| brawlMgr | LaunchMatch | fixed | `crates/space-sim/src/services/brawl/brawl_mgr.rs` | CustomNotify refusal |
| brawlMgr | LeaveFight | fixed | `crates/space-sim/src/services/brawl/brawl_mgr.rs` | CustomNotify refusal |
| brawlMgr | ChooseSpawnDungeon | fixed | `crates/space-sim/src/services/brawl/brawl_mgr.rs` | CustomNotify refusal |
| brawlMgr | launch_match | fixed | `crates/space-sim/src/services/brawl/brawl_mgr.rs` | CustomNotify refusal |
| brawlMgr | StartNewPlayerFight | fixed | `crates/space-sim/src/services/brawl/brawl_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | EnableSkillUpgrade | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | Step3 | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | ChangeZoneStatusToPreset | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | ActiveGate | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | GenerateCloud | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | CollectCloud | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | ReleaseCloud | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | SpawnFakePlayer | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | UnlimitedEntropy | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | ActiveEntropyModule | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | Leave | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | Step2 | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlNewPlayerMgr | Step1 | fixed | `crates/space-sim/src/services/brawl/brawl_new_player_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | FetchCharacterData | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | None and requester-only OUTSIDE notification |
| brawlGameplayMgr | DropCloud | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | AutoEquip | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | ActiveEntropyModule | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | UpgradeEntropyModule | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | UnlockEntropyModule | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | ReleaseCloud | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | CollectCloud | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |
| brawlGameplayMgr | TakeKillingMedal | fixed | `crates/space-sim/src/services/brawl/brawl_gameplay_mgr.rs` | CustomNotify refusal |

## Support and reports

Support history, messages and categories are closed. No reports or tickets are
accepted and no support backend, redirect or JWT is provided. The Serenity
answer preserves the legacy petition display; it does not identify the server
region or enable external support.

| service | method | status | handler | answer |
|---|---|---|---|---|
| ingamereport | report_inappropriate_language | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_offensive_mail | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_macro_use | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_questionable_transaction | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_inappropriate_character_name | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_exploit_abuse | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_gambling | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_other | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| ingamereport | report_protection_of_minors | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | GetUserCatalogCountry | out-of-scope | no handler | unhandled |
| petitioner | MayPetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | GetCategoryProperties | out-of-scope | no handler | unhandled |
| petitioner | PropertyPopulationInfo | out-of-scope | no handler | unhandled |
| petitioner | GetClientPickerInfo | out-of-scope | no handler | unhandled |
| petitioner | CreatePetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | GetCategoryHierarchicalInfo | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Tuple of four empty dictionaries |
| petitioner | MarkAsRead | out-of-scope | `crates/space-sim/src/services/fixed.rs` | None acknowledgement |
| petitioner | GetMyPetitionsEx | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Empty list |
| petitioner | GetClaimedPetitions | out-of-scope | no handler | unhandled |
| petitioner | UpdatePetitionRating | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | AddPetitionRating | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | GetPetitionQueue | out-of-scope | no handler | unhandled |
| petitioner | GetQueues | out-of-scope | no handler | unhandled |
| petitioner | GetCategories | out-of-scope | no handler | unhandled |
| petitioner | GetLog | out-of-scope | no handler | unhandled |
| petitioner | GetPetitionMessages | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Empty list |
| petitioner | PetitioneeChat | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | PetitionerChat | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | DeletePetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | CancelPetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | ClosePetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | UnClaimPetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | EscalatePetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | ClaimPetition | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| petitioner | IsSerenity | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Bool true |
| petitioner | HasOpenTickets | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Bool false |
| petitioner | GetZendeskJwtLink | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |

## External platform login compatibility

External guard, SDK, RMT, authentication and payments remain out of scope. These
exact compatibility answers use `crates/space-sim/src/services/fixed.rs`; they
issue no external credential, URL, order or identity and initiate no external
effect. Browser authentication may already have opened an external URL before
the server refuses its RPC. The external multi-login blocker is disabled; this
does not change normal account live-session admission.

| service | method | status | handler | answer |
|---|---|---|---|---|
| kiringMgr | GetEveGuardServerAddress | out-of-scope | fixed.rs | CustomNotify refusal, preventing fallback URL |
| kiringMgr | ShouldKickCheater | out-of-scope | fixed.rs | Bool false |
| kiringMgr | RMTQuerySellOrdersByCharacterID | out-of-scope | fixed.rs | Empty list |
| kiringMgr | GetUnisdkPaymentConfig | out-of-scope | fixed.rs | Empty dict |
| kiringMgr | RMTSellIsk | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTSignup | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTCancelSignup | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTSellCharacter | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTRetrySaleOrder | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTRetrySaleOrderWhenLogin | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTTakeBackItem | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTTakeBackItemWhenLogin | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | RMTTakeAwayItem | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | PerformKiringServerSideAuthenticationFromCode | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | GetSAuthAid | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | PlaceKiringOrder | out-of-scope | fixed.rs | CustomNotify refusal |
| kiringMgr | ActivateRedeemingCode | out-of-scope | fixed.rs | CustomNotify refusal |
| eveguard_report | verify_cloud_game_disable_key | out-of-scope | fixed.rs | Bool false |
| eveguard_report | heartbeat_started | out-of-scope | fixed.rs | None |
| eveguard_report | heartbeat_stopped | out-of-scope | fixed.rs | None |
| multiLoginBlocker | Login | out-of-scope | fixed.rs | Bool true |

The following `kiringMgr` queries are out of scope and have no handler:
`CanSellCharacterToSpecific`, `GetZhStoreOfficialWebsiteUrl`,
`RMTQuerySellOrderList`, `RMTQueryBuyOrderList`, `RMTQueryHistoryOrderList`,
`RMTQuerySignupState`, `RMTQuerySellISKLimitations`,
`RMTQuerySellCharacterLimitations`, and `RMTQueryISKRecommendPrice`.

## Connection language

`authentication.SetLanguageID(languageID)` accepts one ASCII alphabetic token
of 2-8 bytes, with no keyword arguments, on an authenticated connection.
It uppercases the token, updates the active session and the connection's
login snapshot, and returns `None`. Session rebuilding from that login retains
the language; a new login does not inherit a persisted account preference.
The call does not load client localization resources. Unauthenticated or
malformed requests are refused without changing either language value.

## Platform tools and external verification

The client calls EnvSDK methods only when `envsdk_enabled` is on; the server
never enables it, and turning it on locally is unsupported. Existing browser
flagged-site hash and list replies are unchanged. No external verification,
webview proof, moderation, QA operation, proxy or upload is implemented.

| service | method | status | handler | answer |
|---|---|---|---|---|
| faceverifyMgr | FaceVerifySucceed | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| webviewAuthService | GetWebviewForwardToken | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| browserLockdownSvc | GetDefaultHomePage | out-of-scope | no handler | unhandled |
| browserLockdownSvc | IsBrowserInLockdown | out-of-scope | no handler | unhandled |
| eveacsMgr | RequestHttpMethod | out-of-scope | no handler | unhandled |
| eveacsMgr | UploadReport | out-of-scope | no handler | unhandled |
| authentication | AmUnderage | out-of-scope | no handler | unhandled |
| authentication | AccruedTime | out-of-scope | no handler | unhandled |
| publicQaToolsServer | SlashCmd | out-of-scope | no handler | unhandled |
| publicQaToolsServer | CanGiveItemForMultifit | out-of-scope | no handler | unhandled |
| machoNet | SetGlobalConfigValue | out-of-scope | no handler | unhandled |
| machoNet | ReloadClientCodeHash | out-of-scope | no handler | unhandled |
| localizationServer | ReloadFSDPickle | out-of-scope | no handler | unhandled |
| marsRPCMgr | test1 | out-of-scope | no handler | unhandled |
| marsRPCMgr | test2 | out-of-scope | no handler | unhandled |
| marsRPCMgr | test7 | out-of-scope | no handler | unhandled |
| marsRPCMgr | test9 | out-of-scope | no handler | unhandled |
| marsRPCMgr | testSpawnNPC | out-of-scope | no handler | unhandled |
| serviceGatewayMgr | qa_is_hijack_mode_enabled | out-of-scope | no handler | unhandled |
| serviceGatewayMgr | qa_disable_hijack_mode | out-of-scope | no handler | unhandled |
| serviceGatewayMgr | qa_enable_hijack_mode | out-of-scope | no handler | unhandled |
| envsdkGateway | CheckMessageValid | out-of-scope | no handler | unhandled |
| envsdkGateway | CheckNameValidEx | out-of-scope | no handler | unhandled |
| envsdkGateway | CheckSearchValid | out-of-scope | no handler | unhandled |
| cache | Rowset | out-of-scope | no handler | unhandled |

## Daily goals

These public gateway methods are claimed by `crates/space-sim/lua/daily_goals.lua` and execute the scoped native daily-goal operation. They require an authenticated account and its online character.

| service | method | status | answer |
|---|---|---|---|
| `eve_public.dailygoal.api` | `GetAllCurrentRequest` | handled | Current goals and progress |
| `eve_public.dailygoal.api` | `GetRequest` | handled | One goal by UUID |
| `eve_public.dailygoal.api` | `GetAllWithRewardsRequest` | handled | Paged reward history |
| `eve_public.dailygoal.api` | `RedeemRequest` | handled | Atomically redeem eligible rewards |
| `eve_public.dailygoal.api` | `PayForCompletionRequest` | handled | Pay to complete an eligible current ordinary goal |
| `eve_public.dailygoal.api.admin` | `ProgressRequest` | handled | Authorized, audited QA progress |

QA requires the dedicated account allowlist, a freshly checked QA role, ownership and an online matching session; its original request UUID identifies the audit and replay. A malformed QA correlation UUID returns 400 before Lua. Retired `GetAllCompletedWithEntitlementsRequest`, `RedeemAllRequest` and `SubscribeRequest`, and unknown methods in this namespace, return 501 without a default fallback. An authenticated request when the required runtime is unavailable returns 500, not an empty success.

`CurrentGoalsNotice`, `ProgressedNotice`, `CompletedNotice` and `RedeemedNotice` are best-effort after commit; reconnect and Get recover committed state. Actual subscription-grade changes refresh qualification, and online rollover is bounded. Contribution metadata is preserved from the authored source: Type and Identity matchers retain their distinct branches and descriptor-defined checked integer widths, rather than being flattened or silently truncated.
Both `machoNet.GetGlobalConfig` and handshake `config_vals` publish `ld-daily-goals-enabled-feature-flag` and `ld-daily-goal-payment-enabled-feature-flag` from the same deployment configuration. `game.daily_goals.enabled` closes new assignment, natural and QA progress, and new payments; `game.daily_goals.payments_enabled` closes only new payments. The payment flag is true only when both settings are enabled. Existing successful payment receipts still replay without a second charge. History reads and eligible reward redemption remain available through the retained content host. Disabling Lua entirely makes that host unavailable and is not a safe way to suspend daily goals.
`/dailygoals regen` and `/dailygoals expire <uuid>` use the dedicated Rust QA entry in `crates/space-sim/src/services/slash/daily_goals.rs`, before generic GM or Lua slash admission. Both require the persisted QA role, account allowlist and real selected online account/character ownership; ordinary GM authority does not bypass those checks. Regeneration is refused while daily goals are disabled. It rebuilds only the four ordinary goals in a new day generation under that day's retained policy. The same day's unique bonus row is retained, including its unfinished progress floor; a completed bonus is not awarded again. The month, earned history, payment tiers and claimed receipts are not reset. Expiry remains available while disabled and only voids the caller's unpaid, undelivered rights; paid goals are refused and delivered assets are never withdrawn. Mutations and `regen`/`expire` entries in `game.daily_goal_admin_audit` commit together before `CurrentGoalsNotice` is sent.
Ordinary goals from an older generation do not contribute to the replacement generation. Monthly progress continues to count distinct bonus-completion dates, not regenerated ordinary goals.
For a voided goal, the wire expiry is the earlier of its period end and void time, and the response exposes no claimable earnings. Persisted earned and claimed reward records remain intact; voiding is not asset withdrawal.

## Ship adaptation

The shipped Lua package claims five exact methods when adaptation content is configured. Replies use descriptor-backed protobuf text, not JSON. Reads do not create a subject. Retained historical user balances remain readable when adaptation content is unavailable.

| service | method | status | handler | answer |
|---|---|---|---|---|
| shipAdaptionMgr | fetch_tree_data | handled | `crates/space-sim/lua/ship_adaption_mgr.lua` | Published tree identity notification; unknown tree refused |
| shipAdaptionMgr | fetch_missions | handled | `crates/space-sim/lua/ship_adaption_mgr.lua` | Inactive mission notification |
| shipAdaptionMgr | fetch_user_data | handled | `crates/space-sim/lua/ship_adaption_mgr.lua` | Identity and zero-filled known chip balances |
| shipAdaptionMgr | InjectChips | handled | `crates/space-sim/lua/ship_adaption_mgr.lua` | Consume an eligible physical injector and credit its attribute-defined virtual currency |
| shipAdaptionMgr | call_chip_exchange | handled | `crates/space-sim/lua/ship_adaption_mgr.lua` | Debit quoted chips and credit LP |
| shipAdaptionMgr | call_finish_node_mission, call_assign_mission, call_unlock_node | fixed | `crates/space-sim/src/services/ship_adaption/` | Unsupported, no effect |

Successful writes return `None`; injection sends `OnItemChange` then `OnUserResponsed`, exchange sends `OnLPChange`, `OnUserResponsed`, then `OnChipExchangeSuccessed`. Balances, including exhausted zero rows, survive restart. Client source exposes an ordinary injector menu; the normal exchange-window entry is unproved, and write-side client cache refresh is not guaranteed. The matching build has no injector or positive acquisition path here for small, medium and large currencies; pre-existing quoted balances remain readable and exchangeable. Node, task and effect gameplay is not implemented; there is no ISK, skill, SP or bonus grant.

## World task and event catalogue

These fixed compatibility boundaries do not implement gameplay. World tasks are
closed in global configuration; forced-open panels see zero data and may poll
user data once per second because the recovery timestamp is zero.

| service | method | status | handler file | answer |
|---|---|---|---|---|
| worldTaskMgr | RequestAllTask | fixed | `crates/space-sim/src/services/world_tasks.rs` | None and empty task notification |
| worldTaskMgr | RequestUserData | fixed | `crates/space-sim/src/services/world_tasks.rs` | None and zero user-data notification |
| worldTaskMgr | ActiveTask | fixed | `crates/space-sim/src/services/world_tasks.rs` | Unsupported error |
| worldTaskMgr | AbortedTask | fixed | `crates/space-sim/src/services/world_tasks.rs` | Unsupported error |
| worldTaskMgr | Search | fixed | `crates/space-sim/src/services/world_tasks.rs` | Unsupported error |
| worldTaskMgr | Select | fixed | `crates/space-sim/src/services/world_tasks.rs` | Unsupported error |
| worldTaskMgr | SubmitItems | fixed | `crates/space-sim/src/services/world_tasks.rs` | Unsupported error |
| worldTaskMgr | Complete | fixed | `crates/space-sim/src/services/world_tasks.rs` | Unsupported error |
| worldTaskContentMgr | GetDungeonShipRestrictions | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| taleMgr | get_active_tales_by_template | fixed | `crates/space-sim/src/services/fixed.rs` | Empty list |
| taleMgr | GetGlobalWorldEventTales | fixed | `crates/space-sim/src/services/fixed.rs` | Empty list |
| custom_agency_provider | get_content_data | fixed | `crates/space-sim/src/services/fixed.rs` | Empty list |
| custom_agency_provider | warp_to_content | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |

## Operations tutorial

These fixed compatibility answers do not implement tutorial gameplay.

| service | method | status | handler file | answer |
|---|---|---|---|---|
| operationsManager | get_character_progress | fixed | `crates/space-sim/src/services/fixed.rs` | Empty dictionary |
| operationsManager | get_active_category_id | fixed | `crates/space-sim/src/services/fixed.rs` | None |
| operationsManager | get_operations_completed_at_least_once | fixed | `crates/space-sim/src/services/fixed.rs` | Empty list |
| operationsManager | get_mission_avoidance_systems | fixed | `crates/space-sim/src/services/fixed.rs` | Empty list |
| operationsManager | skip_task | fixed | `crates/space-sim/src/services/fixed.rs` | False |
| operationsManager | activate_operation_in_solar_system | fixed | `crates/space-sim/src/services/fixed.rs` | False |
| operationsManager | is_category_complete | fixed | `crates/space-sim/src/services/fixed.rs` | False |
| operationsManager | can_character_play_the_tutorial | fixed | `crates/space-sim/src/services/fixed.rs` | False |
| operationsManager | get_tutorial_state | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | is_main_tutorial_finished | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | has_skipped_tutorial | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | start_site | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | complete_category_for_character | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | block_task | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | unblock_task | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | get_category_state | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| operationsManager | process_client_event | fixed | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| keeper | GetOperationSpawnpointSolarSystem | fixed | `crates/space-sim/src/services/fixed.rs` | None |
| keeper | IsOperationSite | fixed | `crates/space-sim/src/services/fixed.rs` | False |
| keeper | GetLevelEditor | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Unsupported error |
| beyonce | GetOperationSpawnpointPosition | fixed | `crates/space-sim/src/services/ship/beyonce.rs` | Unsupported error |

Initialization reads empty progress and no active category; the client therefore
does not request starting a site or unblocking its first active operation task.
Unsupported errors are refusals, not verified successful protocol responses.
AIR remains disabled and its separate skipped-state behavior is unchanged.
The editor refusal returns no editor object, so its subsequent object binding is
unreachable. Tutorial scenes and their gameplay remain unsupported.

## Node graph QA

Server graph QA tools are out of scope. Server graph execution remains unsupported. Subscription returns no active graphs,
cleanup succeeds without state, and controls explicitly refuse execution.

| service | method | status | handler file | answer |
|---|---|---|---|---|
| node_graph | qa_subscribe | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | Empty dictionary |
| node_graph | qa_unsubscribe | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | None |
| node_graph | qa_start_node_graph | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | Unsupported error |
| node_graph | qa_stop_node_graph | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | Unsupported error |
| node_graph | qa_start_node | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | Unsupported error |
| node_graph | qa_stop_node | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | Unsupported error |
| node_graph | qa_stop_active_nodes | out-of-scope | `crates/space-sim/src/services/npe/node_graph.rs` | Unsupported error |

## Achievements

| service | method | status | handler file |
|---|---|---|---|
| `eve_public.achievement.definition.api.cdn` | `GetLatestRequest` | handled | `crates/space-sim/src/gateway/achievements/definition.rs` |
| `eve_public.achievement.api` | `GetRequest` | handled | `crates/space-sim/src/gateway/achievements/achievement.rs` |
| `eve_public.achievement.category.api` | `GetRequest` | handled | `crates/space-sim/src/gateway/achievements/category.rs` |
| `eve_public.achievement.showcase.api` | `GetCharacterScoreRequest` | handled | `crates/space-sim/src/gateway/achievements/showcase.rs` |
| `eve_public.achievement.reward.api` | `GetUnclaimedRequest`, `ClaimRequest` | handled | `crates/space-sim/src/gateway/achievements/reward.rs` |
| `eve_public.achievement.api.admin` | `ResetAllRequest`, `AddProgressRequest`, `CompleteRequest`, `ResetRequest` | trusted online QA and current account QA role | `crates/space-sim/src/gateway/achievements/admin.rs` |

The definition checkpoint points to the unchanged catalogue at `/content/achievements`, served for GET and HEAD (HEAD omits the body). Version and CRC are computed when the verified catalogue loads.

Claims accept either source type. For the client category-reward source quirk, an `achievement_source` naming a category is accepted only when the milestone belongs to that exact category and the caller has earned it. Duplicate claims return 410. Achievement `GetRequest` does not reinterpret a category UUID and returns 404. Progress and reward state are durable; notifications are post-commit and reads recover state after a missed notice.

## Character titles

All paths below are in `crates/space-sim/src/gateway/character_titles/`.

| service | method | status | handler |
|---|---|---|---|
| `eve_public.cosmetic.character.title.definition.api` | `GetLatestRequest` | handled | `definition.rs` |
| `eve_public.cosmetic.character.title.api` | `GetOwnedRequest` | handled | `api.rs` |
| same | `GetEquippedForCharacterRequest` | handled, public user query | `api.rs` |
| same | `EquipRequest`, `UnequipRequest` | handled, caller's own character | `api.rs` |
| `eve_public.cosmetic.character.title.api.admin` | `GrantRequest`, `RevokeRequest` | handled, trusted online GM plus database GM role | `admin.rs` |

The immutable verified catalogue and checkpoint use the original `/content/titles`
bytes, version and CRC. No separate static business table or checkpoint is created.
Owned pages are ordered by UUID bytes and continue strictly after an owner-scoped,
versioned cursor; concurrent removal of earlier titles cannot shift later pages.
An empty next token ends traversal. New grants behind a cursor require a fresh
traversal, as do changes after the last page; pages are not a database snapshot.

Equipment returns exactly `title` or `no_title = true`. Public query targets never
become caller identity. Equipment requires ownership; the composite foreign key
cascades equipment removal when ownership is revoked. All mutations use the real
transaction runner, character row lock and post-commit outbox. The GM operation
calls the same in-transaction grant receiver a future reward transaction can use;
duplicates do not grant twice and no grant automatically equips.

`GrantedNotice` and `RevokedNotice` target the owning character. `SetNotice`
targets the owner and live applications interested through a successful public
equipped query, never every pilot in the solar system. Definition checks are
application-targeted `CheckVersionNotice` with the actual startup version on
owned-list synchronization. Notices are ephemeral; reconnect reads are authoritative.
Same-character write publication is ordered through the existing notice registry.
The client listener does not subscribe to `SetAllInBubbleNotice`, so none is sent.
GM requests have no target-character parameter. Client QA UI visibility does not
grant server permission: a QA-only account is not a GM.

## Character selection

| service | method | status | handler file |
|---|---|---|---|
| charUnboundMgr | GetQAStarterSystemIDs | fixed | `crates/space-sim/src/services/fixed.rs` |
| charUnboundMgr | GetCharacterInfo | fixed | `crates/space-sim/src/services/fixed.rs` |

The QA starter-system override list is empty; normal starter-system allocation is unchanged. The legacy petition window offers no character choices before character selection. Support submissions are refused and categories are empty.

## Character read models

| service | method | status | handler file |
|---|---|---|---|
| paperDollServer | GetPaperDollDataBatch | handled | `crates/social/src/character/paper_doll_server.rs` |
| charMgr | GetCharacterCreationDate | handled | `crates/social/src/character/profile.rs` |
| charMgr | GetPrivateInfo | handled | `crates/social/src/character/profile.rs` |
| charMgr | GetOrganizationInfoForCharacters | handled | `crates/social/src/character/profile.rs` |
| charMgr | GetRecentShipKillsAndLosses | handled | `crates/social/src/character/profile.rs` |
| charMgr | SetCharacterDescription, GetCharacterDescription, GetPublicInfo, GetPublicInfo3 | handled | `crates/social/src/character/char_mgr.rs` |
| charMgr | GetOwnerNoteLabels, AddOwnerNote, EditOwnerNote, GetOwnerNote, RemoveOwnerNote | handled | `crates/social/src/character/owner_notes.rs` |
| charMgr, characterRenameMgr | Rename, GetDetails | handled | `crates/social/src/character/rename.rs` |
| charUnboundMgr | UpdateCharacterGender, UpdateCharacterBloodline | handled | `crates/social/src/character/recustomization.rs` |
| charMgr | GetPaperdollState | handled | `crates/social/src/character/recustomization.rs` |

Batch appearance reads return integer character keys, deduplicate requested IDs,
and retain `None` for missing, deleted or appearance-less characters. Malformed
stored appearances are errors. Creation dates are native UTC datetime values,
not FILETIME integers; private profiles retain the separate FILETIME contract.
Private reads authorize the active character or a live same-corporation member,
not a cached session corporation. Organization reads omit unknown characters
and retain NPC corporation IDs; militia membership is not inferred.

Character biographies persist once and feed all three public description readers. The client's 2500 UTF-16 code-unit rich-text limit includes tags; over-limit input is refused, not truncated, and an empty value clears the biography. Notebook ownership is always the selected character. Labels are returned in note-ID order, repeated setting labels support independent chunks, two-argument edits preserve the body, and an explicit empty third argument clears it. Reads return the client's single-element note list; missing or foreign reads/edits are refused, and removal affects only the one owner-scoped note ID.

Character rename requires the enabled configuration and a persisted GM-granted chance. Name validation and collision handling share creation rules; a collision does not consume a chance. Successful commits refresh the live profile and publish owner-cache/chance notifications. Rename and recustomization cards remain outside this grant mechanism.

Gender and bloodline changes require account ownership, a nondeleted character, matching selected identity when in game and the exact paperdoll permission. Bloodlines must match the existing race. Before changing bloodline, a missing stored training-base snapshot is frozen from the old base attributes in the same transaction, without consuming respecs or changing respec dates. Full appearance storage checks affected rows and consumes resculpt permission only on success; the legacy bloodline completion consumes full-recustomization permission. Selection and GetPaperdollState read the same stored state.

Personal combat history pages final kills and piloted character losses
independently using exclusive descending kill-ID cursors, then merges distinct
reports in descending order. Unpiloted asset reports are excluded. The shared
report encoder preserves complete historical kill, alliance and war snapshots.

## Planetary compatibility

| service | method | status | handler file |
|---|---|---|---|
| planetMgr | GetPlanetsForChar | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetMyLaunchesDetails | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetFullNetworkForOwner | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetCommandPinsForPlanet | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetExtractorsForPlanet | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetPlanetInfo | handled | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetPlanetResourceInfo | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetResourceData | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | UserAbandonPlanet | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | UserUpdateNetwork | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMGetLocalDistributionReport | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | UserLaunchCommodities | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | UserTransferCommodities | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GetProgramResultInfo | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMForceInstallProgram | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMConvertCommandCenter | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMAddCommodity | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMGetSynchedServerState | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMRunDepletionSim | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMGetCompleteResource | fixed | `crates/space-sim/src/services/planet_mgr.rs` |
| planetMgr | GMCreateNuggetLayer | fixed | `crates/space-sim/src/services/planet_mgr.rs` |

Planet metadata is loaded from the SDE. Colony and resource reads return empty compatibility values, not simulated colonies or fabricated resources; gameplay actions are refused. Planetary gameplay remains unsupported.

## Station

| service | method | status | handler file |
|---|---|---|---|
| stationSvc | GetStationsForOwner | handled | `crates/space-sim/src/services/station/station_svc.rs` |
| stationSvc | GetStation | handled | `crates/space-sim/src/services/station/station_svc.rs` |
| stationSvc | GetSolarSystem | handled | `crates/space-sim/src/services/station/station_svc.rs` |
| stationSvc | GetAllianceSystems | handled | `crates/space-sim/src/services/station/station_svc.rs` |
| stationSvc | GetSystemsForAlliance | handled | `crates/space-sim/src/services/station/station_svc.rs` |
| station | GetGuests | handled | `crates/space-sim/src/services/character/station.rs` |

NPC station and solar-system data comes from static data; alliance-system rows come from committed sovereignty.

## Sovereignty

| service | method | status | handler file |
|---|---|---|---|
| sovMgr | GetSystemSovereigntyInfo | Lua claim | `crates/space-sim/lua/sovereignty_rpc.lua` |
| sovMgr | GetInfrastructureHubInfo | Lua claim | `crates/space-sim/lua/sovereignty_rpc.lua` |
| sovMgr | GetSovStructuresInfoForSolarSystem | Lua claim | `crates/space-sim/lua/sovereignty_rpc.lua` |
| sovMgr | GetSovStructuresInfoForLocalSolarSystem | Lua claim | `crates/space-sim/lua/sovereignty_rpc.lua` |
| allianceRegistry | GetAllianceSovereigntyStructuresInfo | Lua claim | `crates/space-sim/lua/sovereignty_rpc.lua` |
| allianceRegistry | GetCapitalSystemInfo | Lua claim | `crates/space-sim/lua/sovereignty_rpc.lua` |
| allianceRegistry | SetCapitalSystem | Lua claim; live executor director | `crates/space-sim/lua/sovereignty_rpc.lua` |
| allianceRegistry | CancelCapitalSystemTransition | Lua claim; live executor director | `crates/space-sim/lua/sovereignty_rpc.lua` |
| allianceRegistry | GetPrimeTimeInfo | Lua claim; live alliance member | `crates/space-sim/lua/sovereignty_rpc.lua` |
| allianceRegistry | SetPrimeHour | Lua claim; live executor director | `crates/space-sim/lua/sovereignty_rpc.lua` |
| devIndexManager | GetDevelopmentIndicesForSystem | Lua claim | `crates/space-sim/lua/dev_index_manager.lua` |
| devIndexManager | GetAllDevelopmentIndices | Lua claim | `crates/space-sim/lua/dev_index_manager.lua` |

These exact claims use the typed sovereignty snapshot and shared Rust wire encoder. The legacy Hub info describes a claim, so a neutral physical Hub returns `None` there while remaining in the structure list. Alliance structure results contain the two legacy projections of the same physical Hub, not two structures, and a third campaign-score rowset with `sourceItemID`, signed `teamID` and fractional `score`. Campaign start/event/occupancy fields and the local/remote `campaignState` describe the same committed source Hub epoch and frozen ADM.

Capital selection preserves a seven-day transition and independent thirty-day appointment/loss cooldowns: the effective deadline is their maximum. A same-candidate/same-claim retry is unchanged; selecting the current capital cancels a pending choice without clearing cooldown. Only a real ownership-set change performs singleton initialization or automatic selection. Durable jobs apply overdue appointments at the actual processing time and emit one permanent appointment notice; pending, cancellation and ownership transitions refresh capital information after commit. `GetAlliance` retains social governance and reads the same current-capital policy. Prime hours are 9 through 21 with a forty-eight-hour delayed change.

At the previous day's prime boundary a durable job freezes the following day's symmetric eighteen-hours/ADM window, claim epoch, capital flag and authored/index policy identities. Existing windows never shrink when prime, capital or development changes. The actor admits enemy links only in an active window or unfinished-control overtime; full defender recovery ends overtime. First enemy completion reinforces the owned Hub without changing its owner, freezes source ADM, and persists a uniformly selected time in the defender's window around forty-eight hours later.

A new claim has no previous-day window for its new ownership epoch. Its claim transaction therefore saves an initial current-day snapshot using the actual claim time, current development indices, resulting capital status and initialized prime hour, together with its jobs and committed publication. A claim made inside that day's window immediately exposes its remaining duration; outside the window, enemy capture is still refused. Subsequent days retain the previous-day prime freeze rule, and this initial snapshot never recomputes an existing frozen window.

The command-node campaign starts with four real nodes in legal source-constellation systems and sixty defender score units. Captures move the integer score by seven, clamped to zero through one hundred; wire scores remain fractions. Five-minute growth attempts use the authored 0.2 probability, with at most five live nodes per system and twenty per campaign, and captured nodes are replenished to the target population. Defender victory retains the Hub; attacker victory destroys it and clears sovereignty without automatically claiming it. Persistent notification types 160/161/162 use the reinforcement, event-start and structure-destruction formatter contracts. Node slim items identify `(sourceSystem, eventType, sourceItem, defender)`; node capture uses the source Hub ADM, not the destination system's.


The two development calls require an authenticated character, no binding and no keyword arguments. The single-system call accepts one positive integer identifying a static-data solar system and returns all three attribute-keyed point and trend records even when zero; strategic points are claim-age seconds. The all-system call accepts no arguments and returns candidates with positive points or trend baselines, or a live claim, in ascending system order; inactive systems are omitted. Its records contain military and industrial points and fractional claim-age days. Index notices are sent on level or trend changes; point details otherwise follow the client's 120-second memoize. An unavailable policy or invalid request fails rather than returning fabricated zeroes.

### Skyhook legacy adapters

`crates/space-sim/lua/skyhooks_rpc.lua` claims the domain-specific calls below
before captured retail answers and fixed handlers. Its invocation-scoped host
submits the original authenticated request to `services/skyhooks/mod.rs`,
which routes to one adapter per service; scripts cannot replace the caller,
target or arguments. Generic beyonce calls retain their existing Rust dispatcher,
which delegates only skyhook ownership and matching components to shared services.
When Lua is disabled, only the corporation list, orbital settings read and tax
read enter this same validated dispatcher directly, using authenticated retained
state. Mutations do not receive that bypass.

| service | method | status | result |
|---|---|---|---|
| colonyResourcesMgr | GetMyCorporationSkyhooks | handled; Lua claim | Current corporation's skyhook/type/system/planet/integer-state records |
| planetOrbitalRegistryBroker | GetSettingsInfo | handled; Lua claim | Six-tuple: reinforcement hour, tax KeyVal, standing, alliance permission, standings permission, take ACL |
| planetOrbitalRegistryBroker | UpdateSettings | handled; Lua claim | Persists all settings, including seven nullable tax rates; `None` on success |
| planetOrbitalRegistryBroker | GetTaxRate | handled; Lua claim | Identity-dependent tax fraction or `None` when access is denied |
| sovMgr | AcquireSkyhooks | handled; Lua claim | IDs acquired by the shared ownership transaction, with corporation fees |
| sovMgr | DestroySkyhooks | handled; Lua claim | IDs destroyed by a separate ownership transaction |
| posMgr | AnchorOrbital, UnanchorOrbital | handled; Lua claim | Shared deployment capability checks; unsupported unanchoring is refused |
| beyonce | CmdTransferCorpAssetOwnership | handled; Rust dispatcher | Skyhooks use their independent ownership transaction; Hubs retain their existing lifecycle |
| beyonce | CallComponentFromClient | handled; Rust dispatcher | Matching `orbitalSkyhook.IsCharacterAuthorised`, secure-only integer `ExtractReagentsToShip`, and Silo `linkWithShip.InitiateLink`/GM-only `InitiateLinkQuick` |
| invInventory | ImportExportWithPlanet | handled refusal | PI commodity transfers are unavailable; no item or wallet operation is attempted |

Generic inventory reads and mutations do not grant custody of a deployed
skyhook or Silo. Secure stock uses the dedicated extraction operation; surplus
is available only through the theft result's ordinary loot container. The tax
KeyVal contains corporation, alliance and all five standing bands. These
adapters do not implement planetary colony production or PI imports/exports.

### Sovereignty resource gateway

The exact Lua claims in `crates/space-sim/lua/sov_resources.lua` use the existing scoped gateway host and Rust protocol/authority adapter in `gateway/sov_resources.rs`:

| Request suffix under `eve_public.sovereignty.` | Result |
|---|---|
| `resource.planet.api.GetAllDefinitionsRequest` | Complete compiled planet definitions and semantic version; an equal `known_version` returns 304 without a payload. The `known_version`/`no_known_version` oneof is required. |
| `resource.planet.api.GetDefinitionsVersionRequest` | The exact requested current or retained version; unknown versions return 404, never the current version as a substitute. |
| `resource.star.api.GetAllConfigurationsRequest` | Compiled star identifiers and power. |
| `hub.api.GetResourcesRequest` | Current owning-corporation member's claimed Hub power/workforce; another corporation or invalid live ownership returns 403. Unknown physical Hubs return 404. |

All four requests require an authenticated character. Planet power/workforce and complete reagent split definitions come from `sde_compat.planetresources`; star power comes from `sde_compat.starresources`. The sole startup SDE loader merges distinct per-planet fields and refuses duplicate fields, missing quantities and invalid references or protocol ranges. Registry compilation freezes those facts with the Lua-selected semantic version and dataset digest, using the existing authenticated retained package archive. Runtime static reads issue no static SQL and do not load or cache files on demand.

Reagent quantities and percentages preserve the descriptor's unsigned 32-bit fields; cycle periods are protobuf Durations in seconds. Resource totals and Hub identifiers preserve unsigned 64-bit wire fields, with checked conversion from stored signed quantities. Hub power is local star power plus active-skyhook power; workforce availability incorporates the committed workforce network and local reservations. An absent or inactive skyhook contributes no harvest. Installed-upgrade allocations are the actual priority-forward quantities committed in the same workforce reconciliation transaction, not configured potential demand.

### Sovereignty upgrade and fuel gateway

The exact `hub.upgrade.api` requests are `GetDefinitionsRequest`,
`GetHubUpgradesRequest`, `ProcessConfigurationRequest`, and `UninstallRequest`;
`hub.fuel.api` owns `GetRequest` and `AddRequest`. Each package is under
`eve_public.sovereignty.`. Versioned Lua claims call the shared Rust transaction
kernels. Configuration installs real one-unit items from the current ship;
uninstall permanently destroys the installed item. There is no installation
potential-power cap. Current ownership and Station Manager authority control
configuration; fuel deposits revalidate the configured access group and actual
ship inventory, position and quantity in their transaction.

`sovMgr.GetSovHubFuelAccessGroup`, `SetSovHubFuelAccessGroup`, and
`IsOnLocalSovHubFuelAccessGroup` use the same persistent ACL and live authority.
Clearing the ACL is supported; knowing its identifier or having passed an
earlier local check does not authorize a subsequent deposit.

`HubUpgradesConfiguredNotice`, `HubUpgradesSimulatedNotice`, and
`hub.api.ResourcesSimulatedNotice` use the same gateway codecs as committed
queries, with authorized Character recipients and ordinary post-commit outbox
delivery. No unsubscribed `UninstalledNotice` producer is invented. Source
snapshots carry the retained definition version, ownership epoch and effects
revision; only actually ONLINE upgrades contribute effects.

### Hub analyzer reconnaissance

`dogmaIM.Activate(analyzerID, "doHacking", sovHubID)` accepts both real Data and
Relic Analyzers through the shared analyzer validation/effect path. The existing
`hackingMgr.ClickedOnTile`, `UsedUtilityElement`, `UsedUtilityElementOnVirus`, and
`QuitHackingAttempt` actions drive the sole Rust board engine; there is no second
Hub board service or RPC that reveals upgrades directly.

A successful terminal sends the hacker a DirectClient
`OnSovHubHacked(sovHubID, upgrades)`. The second argument is an ordered list of
KeyVals exposing exactly `typeID` and `powerState`, matching
`eve/client/script/ui/services/sovSvc.py::OnSovHubHacked`. Order is committed
installation priority, not numeric type order. An existing Hub with zero
installations sends an empty list. Missing/destroyed Hubs and activation-epoch
mismatches refuse completion without sending this event; ordinary loss and
unfinished quit also disclose nothing. Quit retries of a retained Won game use
the same typed completion and original epoch. Fuel and ACL fields are private.

The real-gameplay source scenario can export actual notification argument tuples
with `INFINITY_SOV_RECON_CAPTURE`; see [Hub reconnaissance](sovereignty.md#hub-reconnaissance)
for fixture prerequisites and coverage boundaries. Source assertions, a real
server run, original-bytecode consumption, and native GUI/live transport are
separate evidence categories, not interchangeable acceptance claims.


### Workforce gateway

`crates/space-sim/lua/workforce.lua` claims exactly four requests under
`eve_public.sovereignty.hub.workforce.api.`:

| Request | Result |
|---|---|
| `GetConfigurationRequest` | The real Hub's inactive/transit/import/export configuration. Sources are solar-system identifiers, not Hub identifiers. |
| `ConfigureRequest` | One atomic configuration edit, including the corresponding changes at source/destination Hubs. Requires current owning-corporation management authority; returns an empty success only after commit. |
| `GetStateRequest` | Effective import quantities or export `connected(destination_system, exported_quantity)` / `disconnected(local_reserve)` state. |
| `GetNetworkableHubsRequest` | Reachable same-alliance peer Hubs, excluding the requested Hub, with their system, configuration and effective state. Intermediate Hubs must be in transit mode. |

All requests require an authenticated online identity; reads require current
same-alliance membership. Malformed modes, missing destination oneofs and
unsigned quantities outside the stored signed range return 400. Unauthorized or
invalid business configurations return 403. IDs and amounts retain their
descriptor widths and never truncate through a 32-bit quantity conversion.

The exact notice names are
`eve_public.sovereignty.resource.transfer.workforce.api.ConfiguredNotice` and
`eve_public.sovereignty.resource.transfer.workforce.api.StateChangedNotice`.
They carry the Hub, solar system, and old/new configuration or state using the
same codec as queries. The producer queues them inside the actual transaction
for current authorized alliance members (or the losing claim's recipients);
the existing gateway outbox publishes only after commit. Ephemeral notices are
not durable replay: queries recover committed state after reconnect or restart.


## Structure compatibility

| service | method | status | handler file |
|---|---|---|---|
| structureSettings | CharacterGetServices | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureGuests | GetGuests | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureHangarViewMgr | GetMyHangarViewState | fixed | `crates/space-sim/src/services/fixed.rs` |

Structure service and guest reads return empty mappings. The hangar view returns default display attributes, not actual structure health or timer state. Player structure gameplay and the remaining structure methods are deferred.

## RW loyalty-point stations

| service | method | status | handler file |
|---|---|---|---|
| RWManager | get_closest_rw_stations | fixed | `crates/space-sim/src/services/fixed.rs` |

The nearest-station mapping is empty because RW stations and gameplay are not modelled. Ordinary NPC LP station lookup and LP balances are unaffected; RW gameplay remains deferred.

## Universal name search

| service | method | status | handler file |
|---|---|---|---|
| search | Query, QuickQuery | handled | `crates/space-sim/src/services/search.rs` |

`Query` returns integer result-type keys with integer ID lists; `QuickQuery`
returns a deduplicated integer ID list. Empty replies are `{}` and `[]`.
Both use the same literal, case-insensitive matcher: per-word prefixes,
whole words, contiguous whole-word phrases, or the complete name.
The legacy `onlyAltName=True, exact=-1` form matches corporation tickers
and alliance short names exactly. Percent signs and underscores are literal.

Results include active characters, eligible agents, NPC and player corporations,
alliances, factions, regions, constellations, known-space and wormhole systems,
published item types, and NPC stations. Static English and Chinese names,
including composed station names, are loaded once from the SDE.
Player names are read live in bounded keyset pages; nonmatching pages do not
truncate the search. `hideNPC` excludes NPC owners and agents, not map places,
stations or item types. Known unsupported Upwell groups remain empty without
suppressing other requested groups; unknown groups raise `UserError`.

Results are ordered by result type and ID. `Query` retains at most 500
memberships across all groups. `QuickQuery` retains at most 500 unique IDs,
ordered by their earliest matching membership; cross-group duplicates do not
consume the limit. The service adds no name cache, dynamic schema or timer.

## Map compatibility

| service | method | status | handler file |
|---|---|---|---|
| map | GetIndustryJobsOverLast24Hours | handled | `crates/space-sim/src/services/map/map.rs` |
| map | GetInsurgencySystem | fixed | `crates/space-sim/src/services/fixed.rs` |
| map | GetAllRoamingWeatherSystems | fixed | `crates/space-sim/src/services/fixed.rs` |
| map | GetTriglavianMinorVictorySystems | fixed | `crates/space-sim/src/services/fixed.rs` |
| map | GetEdencomMinorVictorySystems | fixed | `crates/space-sim/src/services/fixed.rs` |
| map | GetEdencomFortressSystems | fixed | `crates/space-sim/src/services/fixed.rs` |
| insurgencySolarsystem | GetAllVisibleCampaigns | fixed | `crates/space-sim/src/services/fixed.rs` |

The fixed replies are empty because insurgency, roaming weather, minor-victory and fortress systems, and campaign snapshots are not modelled. Each has the shape its client reader expects: a list for the insurgency membership check, a dictionary for roaming weather, and lists for the others.

`GetIndustryJobsOverLast24Hours` requires a selected character before any result or request refusal. No positional argument, or one `None`, selects all activities. One Python integer representable as `i32` is an equality filter, including nonpositive and unknown activity IDs; an integer outside that range returns an empty Rowset. Other types, multiple arguments and nonempty keyword arguments are refused. Empty results retain the exact `solarSystemID`, `noOfJobs` headers.

One FILETIME sample bounds an inclusive `[now - 24 hours, now]` window. One DAO aggregate counts job rows across all owners and statuses, including retained cancelled and delivered jobs, and sorts by solar system. Counts are positive `i64` values; job and owner identities are not returned. The read performs at most one SQL statement and adds no recurring database work, actor writes, timers, caches or static-data queries. The schema includes an idempotent covering index on `(start_date, activity_id, solar_system_id)`. The similarly named fixed `GetIndustryJobsOverLast` method is unchanged.

## Faction warfare and shipcasters

| service | method | status | handler file |
|---|---|---|---|
| fwWarzoneSolarsystem | GetHQSystemIDs | handled | `crates/space-sim/src/services/station/fw_warzone_solarsystem.rs` |
| fwVictoryPointMgr | GetLocalVictoryPointState, GetAllVictoryPointStates | fixed | `crates/space-sim/src/services/fw_victory_point_mgr.rs` |
| fwCharacterEnlistmentMgr | CreateMyDirectEnlistment, RemoveMyDirectEnlistment | fixed | `crates/space-sim/src/services/agency/fw_character_enlistment_mgr.rs` |
| map | GetFacWarZoneInfo | fixed | `crates/space-sim/src/services/fixed.rs` |
| facWarMgr | GetStats_TopAndAllKillsAndVPs, GetStats_Character, GetStats_Corp, GetStats_Alliance | fixed | `crates/space-sim/src/services/fixed.rs` |
| shipCasterLandingPadMgr | GetFactionLandingPads, GetAllLandingPads | fixed | `crates/space-sim/src/services/fixed.rs` |
| shipCasterLauncherMgr | GetFactionsWithShipcaster | fixed | `crates/space-sim/src/services/fixed.rs` |

Direct enlistment and leaving return explicit unavailable errors; corporation whitelist operations remain available. As server policy, headquarters locations use each warfare faction's static-data home system, not official warzone HQ data. Victory-point reads return compatibility empty states, shipcaster lists are empty, and the closed warzone has zero points with a nonzero maximum. These compatibility answers and refusals do not implement faction warfare: occupation, rewards and shipcaster travel are not implemented.

## Surveys and PVP filaments

| service | method | status | handler file |
|---|---|---|---|
| survey | ClaimSurveyRewards | fixed: none | `crates/space-sim/src/services/fixed.rs` |
| survey | PerformSurveyChecks | fixed: none | `crates/space-sim/src/services/fixed.rs` |
| survey | GetActiveSurveyID | fixed: none | `crates/space-sim/src/services/fixed.rs` |
| pvpFilamentMgr | GetAllEvents | fixed: empty dictionary | `crates/space-sim/src/services/fixed.rs` |
| pvpFilamentMgr | GetActiveEvents | fixed: empty dictionary | `crates/space-sim/src/services/fixed.rs` |
| pvpFilamentMgr | GetMostRecentEvent | fixed: none | `crates/space-sim/src/services/fixed.rs` |
| pvpFilamentMgr | GetNextEventDate | fixed: none | `crates/space-sim/src/services/fixed.rs` |
| pvpFilamentMgr | JoinPVPQueue | unavailable | `crates/space-sim/src/services/fixed.rs` |
| pvpFilamentMgr | LeavePVPQueue | unavailable | `crates/space-sim/src/services/fixed.rs` |

Surveys and PVP events are closed, without reward grants, event persistence or queues. `GetLeaderboard` and `GetCharacterStatistics` are deferred and unhandled: the client cannot request event details without event data.

## Travel and amplification matrix compatibility

| service | method | status | handler file |
|---|---|---|---|
| voidSpaceMgr | ClientIsReady | fixed readiness acknowledgement | `crates/space-sim/src/services/fixed.rs` |
| voidSpaceMgr | VoidSpacePlayerJump | unavailable | `crates/space-sim/src/services/fixed.rs` |
| solarsystemInterferenceMgr | GetLocalInterferenceState, GetAllInterferenceBands | fixed closed display | `crates/space-sim/src/services/fixed.rs` |
| starterShipcasterTravelMgr | CanCharacterJump | unavailable | `crates/space-sim/src/services/fixed.rs` |
| randomJumpMgr | ActivateRandomJumpFilament | unavailable | `crates/space-sim/src/services/fixed.rs` |
| amplificationMatrixSolarsystemMgr | FetchMatrixPacked | empty packed notification | `crates/space-sim/src/services/amplification_matrix.rs` |
| amplificationMatrixSolarsystemMgr | ActiveSkill, InactiveSkill, SyncMatrixDbuff, TransferCash | unavailable | `crates/space-sim/src/services/amplification_matrix.rs` |

The interference reply is a display-only quiescent state, not travel authorization. Matrix fetch reports two empty slots only to the requester; no matrix activation or deposit is performed.

## Encounter Surveillance System

| service | method | status | handler file |
|---|---|---|---|
| dynamicResourceCacheMgr | GetDBSMapData | fixed | `crates/space-sim/src/services/fixed.rs` |
| dynamicResourceCacheMgr | GetESSAgencyData | fixed | `crates/space-sim/src/services/fixed.rs` |
| dynamicResourceCacheMgr | GetESSReserveBankKeys | fixed | `crates/space-sim/src/services/fixed.rs` |
| dynamicResourceCacheMgr | GetESSSystemDetails | fixed | `crates/space-sim/src/services/fixed.rs` |
| dynamicResourceCacheMgr | GetDynamicResourceSettings | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | GetDataForClientSolarSystem | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | GetMainBankTheftsForClientSolarSystem | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | GetReserveBankTheftsForClientSolarSystem | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | IsClientLinkedToReserveBank | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | AttemptLinkToMainBank | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | AttemptLinkToReserveBank | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | RequestMainBankUnlink | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | RequestReserveBankUnlink | fixed | `crates/space-sim/src/services/fixed.rs` |
| essMgr | RequestUnlockReserveBank | fixed | `crates/space-sim/src/services/fixed.rs` |
| dynamicBountyMgr | GetOutputForClientSolarSystem | fixed | `crates/space-sim/src/services/fixed.rs` |

ESS (closed; full ESS is future game content) provides empty agency and map data, keys and histories, inactive system details, and refused link and unlock operations without changes. Settings are inert server policy rather than official gameplay values: durations and divisors are positive, while allocation and payout are zero. No banks, links, payouts, notifications or persistent ESS state are implemented. Dynamic bounty output remains inactive.

## Fighters and positional actions

| service | method | status | handler file |
|---|---|---|---|
| fighterMgr | GetFightersForShip | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/lua/host/client/fighters.rs` |
| fighterMgr | ExecuteMovementCommandOnFighters | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/lua/host/client/fighters.rs` and `crates/space-sim/src/space/fighters/movement.rs` |
| fighterMgr | LoadFightersToTube | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/mod.rs` |
| fighterMgr | UnloadTubeToFighterBay | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/mod.rs` |
| fighterMgr | LaunchFightersFromTubes | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/mod.rs` |
| fighterMgr | RecallFightersToTubes | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/mod.rs` |
| fighterMgr | CmdAbandonFighter | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/custody.rs` |
| fighterMgr | CmdScoopAbandonedFighterFromSpace | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/custody.rs` |
| fighterMgr | CmdActivateAbilitySlots | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/abilities.rs` |
| fighterMgr | CmdDeactivateAbilitySlots | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/abilities.rs` |
| fighterMgr | GetFighterAbilityRearmPerChargeBonusTime | handled | `crates/space-sim/lua/fighter_mgr.lua` → `crates/space-sim/src/services/fighters/queries.rs` |
| warpVectorMgr | UseVector | fixed | `crates/space-sim/src/services/fixed.rs` |
| superWeaponMgr | ActivateSinglePointTargetedModule | fixed | `crates/space-sim/src/services/fixed.rs` |
| superWeaponMgr | ActivateSlashModule | fixed | `crates/space-sim/src/services/fixed.rs` |

The fighter rows describe implemented source routing, not completed runtime or client acceptance. One admitted Lua registry supplies the snapshot and typed mutation bridge; complete public argument decoding precedes actor mutation, and multi-fighter ability actions return per-ID outcomes. The native policy retains published content versions, physical squadron membership and member-local resources. Kamikaze is cost-first and can consume the proven source cohort without later successful target damage; it never refunds or replays an explosion. The native Laser scalar-slot encoder is limited to the two verified weapon effects, not other fighter families; the complete running-client visual chain remains unverified. See [limitations](limitations.md). POS-shield launch and ability restrictions are explicitly deferred to the real POS-shield implementation. The positional and superweapon rows that still say `fixed` above remain compatibility refusals.

## Mining ledger

| service | method | status | handler file |
|---|---|---|---|
| corpMiningLedger | GetObserversWithMiningEvents | fixed | `crates/space-sim/src/services/fixed.rs` |
| corpMiningLedger | GetObserverLedger | fixed | `crates/space-sim/src/services/fixed.rs` |

Corporate mining observers and structure ledger history are unsupported; their queries return empty lists. Personal mining history is unchanged.

## Moon mining and structure compression

| service | method | status | handler file |
|---|---|---|---|
| moonExtractions | GetExtractionAndEventIDFromStructureID | fixed | `crates/space-sim/src/services/fixed.rs` |
| moonExtractions | GetExtractionsForCorp | fixed | `crates/space-sim/src/services/fixed.rs` |
| moonExtractions | GetMoonResourcesForStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| moonExtractions | StartNewExtraction | fixed | `crates/space-sim/src/services/fixed.rs` |
| moonExtractions | FractureChunkWithStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| moonExtractions | CancelExtraction | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureCompressionMgr | DecompressGasInStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureCompressionMgr | GetMyGasDecompressionEfficiency | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureCompressionMgr | CompressItemInStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| autoMoonMining | RequestMiningDetails | fixed | `crates/space-sim/src/services/fixed.rs` |
| autoMoonMining | RequestMiningCycleOutput | fixed | `crates/space-sim/src/services/fixed.rs` |

Extraction reads return an absent extraction and event, an empty list, or an empty resource dictionary. Extraction actions and structure compression and efficiency requests are refused. Automatic miner details are refused so the window closes; cycle output is an empty dictionary. No extraction, compression or automatic drilling is performed.

## Starbases

| service | method | status | handler file |
|---|---|---|---|
| posMgr | GetControlTowers | fixed | `crates/space-sim/src/services/fixed.rs` |
| posMgr | GetTowerSentrySettings | fixed refusal | `crates/space-sim/src/services/fixed.rs` |
| posMgr | GetTowerNotificationSettings | fixed refusal | `crates/space-sim/src/services/fixed.rs` |
| posMgr | GetStarbasePermissions | fixed refusal | `crates/space-sim/src/services/fixed.rs` |
| posMgr | GetMoonForTower | fixed refusal | `crates/space-sim/src/services/fixed.rs` |
| posMgr | GetConsumptionFactor | fixed refusal | `crates/space-sim/src/services/fixed.rs` |

The tower list is empty. Tower-specific settings, permissions, moon and fuel factor requests return a readable refusal; no tower state is created. The starbase window and its conditional tabs have not been exercised with a real client.

## Fleets

| service | method | status | handler file |
|---|---|---|---|
| fleetObjectHandler | Reconnect | handled | `crates/space-sim/src/services/fleets/fleet_object_handler.rs` |
| fleetObjectHandler | LoadFleetSetup, ArrangeMembersByShipType | handled | `crates/space-sim/src/services/fleets/fleet_object_handler.rs` |
| beyonce | GetFleetLocationAndInfo | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | GetFleetState | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | CmdFleetTagTarget | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| sovDashboard | GetCynoJammerState | fixed | `crates/space-sim/src/services/fixed.rs` |

A disconnected member's fleet seat is kept for `fleets.reconnect_timeout_secs` (120 seconds by default, at most 120) so the client can rejoin automatically; seats do not survive a server restart.

`LoadFleetSetup(setupName)` resolves the boss's saved `fleetSetups` character
setting and validates the complete structure before changing live wings,
squads or options. `ArrangeMembersByShipType(wingID, shipTypes,
removeUnqualifiedMember, isCalcMemberCount)` separates read-only counting from
live arrangement/removal; the boss is never removed. Character settings use
real `charMgr` save/get/delete calls with owner-scoped persistent string bytes.
Empty surplus squads/wings are removed; occupied surplus structures are retained
instead of silently evicting or relocating their members. Invalid, missing or
undersized setups are refused before live structure, options or notifications change.

Fleet location queries include online, visible fleet members in the caller's current system. Fleet commanders (the fleet leader, wing commanders and squad commanders) can set or clear target tags for visible targets; members receive their current visible state and explicit clears. Fleet tags are held in process memory. Cynosural jamming is not modeled, so the dashboard reports no interference.

## Ship

| service | method | status | handler file |
|---|---|---|---|
| ship | Undock | handled | `crates/space-sim/src/services/ship/ship.rs` |
| ship | Board | handled | `crates/space-sim/src/services/ship/boarding.rs` |
| ship | StoreVessel | handled | `crates/space-sim/src/services/ship/stored.rs` |
| ship | BoardStoredShip | handled | `crates/space-sim/src/services/ship/stored.rs` |
| ship | LaunchFromContainer | handled | `crates/space-sim/src/services/ship/stored.rs` |
| ship | Eject | handled | `crates/space-sim/src/services/ship/eject.rs` |
| ship | AssembleShip | handled | `crates/space-sim/src/services/fitting/ship.rs` |
| ship | SafeLogoff, AbortSafeLogoff | handled | `crates/space-sim/src/services/ship/safe_logoff.rs` |
| ship | SelfDestruct, AbortSelfDestruct | handled | `crates/space-sim/src/services/ship/self_destruct.rs`; one current in-space ship ID, actor-owned 120-second countdown, ordinary loss settlement |
| shipStanceMgr | SetShipStance | handled | `crates/space-sim/src/services/ship_stance_mgr.rs` |
| dogmaIM | CreateNewbieShip, CreateNewbieBonusItems | handled | `crates/space-sim/src/services/fitting/newbie.rs` |
| ship | CheckEnoughSubSystemToUndock | fixed | `crates/space-sim/src/services/ship/ship.rs` |
| ship | GetDirtTimestamp, ResetDirtTimestamp | handled | `crates/space-sim/src/services/ship/cleaning.rs` |
| shipKillCounter | GetItemKillCountPlayer | handled | `crates/space-sim/src/services/ship/ship_kill_counter.rs` |
| ship | LeaveShip, SetShipPassword | refused | `crates/space-sim/src/services/ship/ship.rs` |
| dogmaIM | AddTargetOBO, RemoveTargetOBO | refused | `crates/space-sim/src/services/dogma/dogma_im.rs` |
| dogmaIM | Activate (anchorDrop, anchorLift) | handled | `crates/space-sim/src/services/ship/deployables/operations.rs` |
| ship | Drop, Scoop, ScoopToFleetHangar | handled | `crates/space-sim/src/services/ship/deployables/` |
| ship | GetShipFittingInfo | handled | `crates/space-sim/src/services/ship/ship.rs` |
| ship | GetShipConfiguration | handled | `crates/space-sim/src/services/ship/configuration.rs` |
| ship | ConfigureShip | handled | `crates/space-sim/src/services/ship/configuration.rs` |
| ship | LaunchDrones | handled | `crates/space-sim/src/services/drones/inventory/launch.rs` |
| ship | ScoopDrone | handled | `crates/space-sim/src/services/drones/inventory/returning.rs` |

The rookie ship request boards a newly created racial rookie ship when the current ship is not already a rookie ship, preserving the previous hull and its contents. Independently, the bonus request grants the six entries of the server-selected racial rookie fit once per character as loose items in the current NPC station hangar. Both use the same embedded catalogue as character provisioning, refuse structure and in-space requests, and return `None` after commit. Actual-client button and hangar-refresh behavior is NOT VERIFIED.

`SafeLogoff()` and `AbortSafeLogoff()` take no arguments. A refused start returns the client's localization-label list without starting a countdown. An eligible start returns an empty list and sends `OnSafeLogoffTimerStarted(deadline)` using simulation-time FILETIME. Abort is idempotent and returns `None`; the original caller dismisses a manually aborted countdown locally, without an extra server abort notification. Action-triggered cancellation sends `OnSafeLogoffAborted(reasonLabel)`. Existing actor, combat and Crimewatch state supplies the conditions; the countdown adds no periodic SQL or Lua work.

Movement, module activation, combat/damage, target locks, cloak, drone operations, launch/jettison/drop, fleet join and ship/session transitions cancel the pending departure. At the deadline, changed conditions produce `OnSafeLogoffFailed(labels)` without a successful departure. Otherwise the original connection's supervisor runs ordinary `leave_world`, sends `OnSafeLogoffActivated()`, flushes and closes its TCP connection. Completion is fenced by the original pilot binding, session and countdown generation, so a timer cannot disconnect a newer login. The server does not model a separate in-space ship self-destruct countdown.

`SetShipStance` takes exactly a positive ship ID and a positive stance key and
answers `None`, which the client ignores. The caller must be the owner of an
assembled stance-capable hull docked in its station hangar or piloting it in
the current system; the hidden mode item and its switch state are covered in
[Effects](effects.md#ship-stances). A different stance is refused while the
persisted cooldown deadline has not been reached, and selecting the current
stance is a successful no-op.

The dirt RPCs take exactly one positive ship ID and require the current location binding. Reads initialize a persistent timestamp for a local physical hull, including visible foreign hulls in space without a fleet or corporation affiliation. Reset applies to an owned singleton ship in the current NPC station hangar, active or inactive, or the current piloted ship in space, and returns the committed FILETIME as a Python long. When the reset hull is live in a loaded system, the commit is followed by the existing `OnSlimItemChange` slim update rather than a dedicated cleaning event; a hull whose incarnation changed after commit keeps the stored timestamp and recovers on its next real load. This describes the service protocol; the real client clean-button UI has not been verified.

The kill-counter call is unbound: the client issues it without a location moniker. It takes exactly one positive ship ID and answers with the hull's real persisted player-kill count as an integer. A caller reads the real count only for a hull its selected character owns, wherever that hull currently rests, or for a foreign hull the shared configuration visibility check authorizes. Every other well-formed query (a foreign hull outside that visibility, a non-ship, a packaged or a missing item) answers `0` rather than a refusal, and only a malformed argument shape is an error. The read never creates a row and grants no GM reach; the GM `/killmark` command is the global view. The stored and returned value is exact; the client's hangar model clamps its own display at 999.

Automatic eligible final blows update the original controlling hull's persisted count in the loss transaction. For a live matching hull the server publishes a kills-only `OnSlimItemChange` using the current stored count; a stale or unloaded incarnation picks it up on its next real load. This server behavior does not verify native decal rendering or hangar refresh.

`ConfigureShip` accepts a dictionary patch of the four boolean keys `FleetHangar_AllowFleetAccess`, `FleetHangar_AllowCorpAccess`, `SMB_AllowFleetAccess` and `SMB_AllowCorpAccess` for the account's currently selected owned ship. It requires the current location-bound ship moniker, in station or space; an unknown key or non-boolean value refuses the entire patch. Settings are owner-bound, default to false and do not carry a previous owner's grants to a new owner. `GetShipConfiguration(shipID)` returns all four keys for an owned ship in the current station hangar or a visible owned ship in space, and for a currently fleet- or corporation-affiliated observer of a visible ship in space. This metadata is available before any switch grants bay contents and without an operational-range check. Foreign docked, unaffiliated or invisible ships are refused. The client's 15-second metadata cache is not an authorization grant.

In space the ship service binds to `(system, GROUP_SOLAR_SYSTEM)`; station configuration uses the current station binding. `StoreVessel(hostID)`, `BoardStoredShip(hostID, shipID)` and `LaunchFromContainer(hostID, itemID)` use current maintenance-bay access and the ship transitions described in [Features](features.md). Store and board return the server's existing ship-state shape; launch returns an empty mutator result. `Eject()` returns the same ship-state shape; the client ignores it. These are server choices, not captured retail response shapes: client wrappers ignore the results. Fleet hangar and maintenance bay opening uses local client wrappers and bound inventory calls, not separate `Open*` remote methods. These checks concern ship and shared-inventory operations, not blanket authorization for other services.

After actor restoration, recovery preserves normal motion of the old unpiloted hull while fencing persistent membership, type, owner and the absence of a pilot.

For a real-client walkthrough, exercise all four switches, store, board and launch, and closed, full, private-inner-hull and out-of-range cases. This walkthrough requires an executable client; server tests are not a substitute for it.

## Navigation

| service | method | status | handler file |
|---|---|---|---|
| beyonce | CmdGotoPoint | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | CmdGotoBookmark | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | CmdAlignTo | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | CmdWarpToStuff | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | CmdWarpToStuffAutopilot | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | CmdFleetRegroup | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | AdminGetBubbleID | handled | `crates/space-sim/src/services/ship/beyonce.rs` |
| beyonce | GetRelativity | handled | `crates/space-sim/src/services/ship/beyonce.rs` |

`CmdGotoPoint` flies the ship towards finite coordinates. `CmdGotoBookmark`, `CmdAlignTo` with `bookmarkID` and `CmdWarpToStuff('bookmark', ...)` use the coordinates stored with the bookmark: the pilot's own bookmark, or one in a shared folder with use, manage or admin access. A view-only, expired, missing or other-system bookmark is refused without movement, and coordinates sent by the client are never used. A bookmark warp can be a fleet warp. `CmdWarpToStuffAutopilot` takes only a celestial or object ID and never reads it as a bookmark. `CmdWarpToStuff` refuses a kind of destination it has no handler for instead of reading its ID as an object. `CmdFleetRegroup` sends the commander's subordinates in the same system who allow regrouping towards the commander's position, without warping; the client does not define the movement, so this is the server's own rule. `AdminGetBubbleID` returns the current solar system ID to a GM, because the server keeps one ballpark per system. `GetRelativity` returns the distance from the ship to a point, the ship's position, the system's current destiny tick and the server's current FILETIME.

For fleet requests, `CmdWarpToStuff` reads the existing `fleetFormationSettings` dictionary with integer `formationType`, `formationSpacing` and `formationSize` fields. Types are Point (0), Sphere (1), Plane (2), Wall (3), Arrow (4) and Relative (5). Spacing choices are 1, 2, 3, 4, 5 and 10 km; size choices are 10, 20, 30, 40, 50 and 100 km, and the two distance choices are independent. Missing settings select Point; explicit malformed or untrained choices are refused rather than downgraded. Non-fleet requests ignore this dictionary. Arrival positions use the existing destiny warp actions and fleet message, with no additional formation message.

Initial space state and subsequent updates are submitted through the same ordered scene channel; rebinding isolates batches from the previous connection. Each outgoing destiny notification contains events for one logical stamp, preserving their original order within that stamp.

## External phone binding

| service | method | status | handler file |
|---|---|---|---|
| mobileCollectMgr | MobileBindSucceed | fixed | `crates/space-sim/src/services/fixed.rs` |

The callback receives a fixed `None` reply only to complete the call; it does not verify or persist a binding. Phone binding, binding state and rewards remain unsupported.

## Wallet

| service | method | status | handler file |
|---|---|---|---|
| account | GetCashBalance | handled | `crates/space-sim/src/services/account.rs` |
| account | GetWalletDivisionsInfo | handled | `crates/space-sim/src/services/account.rs` |
| account | GetEntryTypes | handled | `crates/space-sim/src/services/account.rs` |
| account | GetTransactions | handled | `crates/space-sim/src/services/account.rs` |
| account | GiveCash | handled | `crates/space-sim/src/services/account.rs` |
| account | GiveCashFromCorpAccount | handled | `crates/space-sim/src/services/account.rs` |

`GetTransactions(accountKey, year, month, isCorp)` is the current wallet journal API. It returns a native list of `utillib.KeyVal` records with exactly `transactionID`, `transactionDate`, `entryTypeID`, `ownerID1`, `ownerID2`, `referenceID`, `amount`, `balance` and `description`. The date selector is the last 30 days or a UTC calendar month; the shared account/date index and query limit bound the read. The original personal and corporation panels call the account service's `GetPersonalTransactions` and `GetCorpTransactions`, respectively; neither calls a separate historical journal API.

`GetCashBalance` and `GetTransactions` refuse unreadable corporation divisions with the client's access error, and reject invalid keys rather than falling back to the master wallet. Read authority follows the shared corporation-wallet policy, including accountant/junior-accountant and director/CEO authority where applicable. `GetWalletDivisionsInfo` lists all seven divisions and reports 0 for unreadable divisions. Cash transfers debit and credit their actual personal or corporation wallet accounts and append both journal sides within the same transaction.

Taxed personal rewards contain the net amount and post-tax balance. Their safe YAML description carries the tax reference type, corporation and tax amount for the original `GetDerivedTransactions` consumer: it adds tax to the parent amount and balance and emits one negative tax child. The corporation receives its own real tax-income posting. Journal entry types are served by `GetEntryTypes`; they are not arbitrary labels supplied by a producer. Contract RPC amounts retain the original client-facing floating-point shapes, while storage, fees, escrow, bids and settlement use exact cents.

Native evidence separates retained dispatch bytes, original `KeyVal` decoding, the original account/contract consumers and real UI execution. The original `FmtWalletEntry` consumer is independent of GUI execution: it requires real owner-cache rows, accounting-entry FSD and localization resources; none are fabricated, and missing resources are explicitly **Not covered**. `GetTransactionKeyVal` and the wallet panels import UI classes. `GetDerivedTransactions` and `GetTransactionHint` reach a top-level Trinity import through `walletUtil` and `uix`, so their complete original modules are not executed in a headless substitute. Contract bundle decoding proves only the actual `KeyVal`/list result shape, not original caller execution or live transport delivery.

## Contracts

| service | method | status | handler file |
|---|---|---|---|
| contractProxy | GM_ExpireContract | handled | `crates/space-sim/src/services/contracts.rs` |

Authorized GMs can advance outstanding deadlines. Auctions with bids settle normally;
other contracts retain their escrow for issuer reclamation.

## Shared settings

| service | method | status | handler file |
|---|---|---|---|
| sharedSettingsMgr | StoreSettingLinkAndGetID | handled | `crates/social/src/settings_sharing/shared_settings_mgr.rs` |
| sharedSettingsMgr | GetStoredSharedSetting | handled | `crates/social/src/settings_sharing/shared_settings_mgr.rs` |
| overviewPresetMgr | StoreLinkAndGetID | handled | `crates/social/src/settings_sharing/overview_preset_mgr.rs` |
| overviewPresetMgr | GetStoredPreset | handled | `crates/social/src/settings_sharing/overview_preset_mgr.rs` |

Authenticated players can forward permanent item-filter and fleet-broadcast snapshots to any other signed-in player. Links are not private and cannot be revoked or expired. Payloads use JSON as a YAML subset, with a lowercase SHA-256 digest of the exact encoded UTF-8 bytes.

Overview storage accepts the actual overview dictionary (`presets` is required; general settings and `tabSetup` are optional). It returns only `KeyVal(hashvalue, sqID)`. Retrieval requires the complete `(hashvalue, sqID)` and returns top-level pair-list YAML-compatible text, or `None` on a missing/hash/namespace mismatch. Sequence order and nested pair lists are retained. The shared-setting three-part key and its `settingTypeID` are unchanged.

## Cache boot metadata

| service | method | status | handler file |
|---|---|---|---|
| cache | GetServerVersionAndBuild | handled | `crates/space-sim/src/services/cache.rs` |

The no-argument call returns exactly `(Float(server.boot_version), Int(server.boot_build))` from the login-handshake configuration. It does not require character selection and accepts no keyword arguments.

## Exploration

| service | method | status | handler file |
|---|---|---|---|
| scanMgr | GetSystemScanMgr | handled | `crates/space-sim/src/services/exploration/scan_mgr.rs` |
| scanMgr | QAScanSites | handled | `crates/space-sim/src/services/exploration/scan_mgr.rs` |
| dungeon | DEGetDungeons | handled | `crates/space-sim/src/services/exploration/dungeon.rs` |
| dungeon | DEGetArchetypes | handled | `crates/space-sim/src/services/exploration/dungeon.rs` |
| dungeon | DEGetFactions | handled | `crates/space-sim/src/services/exploration/dungeon.rs` |
| dungeon | DEGetRooms | fixed | `crates/space-sim/src/services/fixed.rs` |
| dungeon | DEGetRoomObjectPaletteData | fixed | `crates/space-sim/src/services/fixed.rs` |
| map | GetConstellationLPData | fixed | `crates/space-sim/src/services/fixed.rs` |
| map | GetSystemsInIncursions | fixed | `crates/space-sim/src/services/fixed.rs` |
| charUnboundMgr | ToggleValidation | fixed | `crates/space-sim/src/services/fixed.rs` |
| charMgr | GetRecentBrawlShipKillsAndLosses | fixed | `crates/space-sim/src/services/fixed.rs` |

QA-role accounts can select exploration targets for full-certainty results. Signature authorization persists per character and is shared with ordinary scanning and warp and bookmark checks.

## Missions and agents

| service | method | status | handler file |
|---|---|---|---|
| epicArcStatus | AgentHasEpicMissionsForCharacter | handled | `crates/space-sim/src/services/missions/epic_arc_status.rs` |
| agentMgr | GetPlausibleMissionIDs | fixed | `crates/space-sim/src/services/fixed.rs` |
| agentMgr | GetMessagesForEpicArcMissions | handled | `crates/space-sim/src/services/missions/agent_mgr.rs` |
| agentMgr | WarpToLocation | handled | `crates/space-sim/src/services/missions/agent_mgr.rs` |
| agentMgr | WarpToAgentInSpace | handled; bound zero-argument call | `crates/space-sim/src/services/missions/agent_mgr.rs` |
| agentMgr | GetAgentLocationWrap, GetSolarSystemOfAgent | handled; shared station or persistent space destination | `crates/space-sim/src/services/missions/agent_mgr.rs` |
| agentMgr | GetCompletedCareerAgentIDs | per-request-ID False compatibility result | `crates/space-sim/src/services/missions/agent_mgr.rs` |

An agent above level 1 offers work only when the pilot's effective standing meets the
level's requirement. The effective standing is the best of the pilot's standings with
the agent, its corporation and its faction, after the standing skills: Diplomacy
applies to negative standings, Connections to non-negative ones, and Criminal
Connections to non-negative standings with the pirate factions (Angel Cartel,
Guristas Pirates, the Blood Raider Covenant, Sansha's Nation, Serpentis and the
Deathless Circle). Standings with the Drifters, Rogue Drones, the Triglavian
Collective and EDENCOM never take a skill bonus, and any adjusted standing of -2 or
worse refuses the request regardless of the best. The bonuses read the pilot's
effective skills, including active expert systems.

Research-agent admission also applies to level 1 and additionally requires the
effective corporation standing to be at least two below the level threshold.
The source contract for research is described in [Features](features.md).
Both `agentMgr.GetMyJournalDetails()` and the bound agent's
`GetMyJournalDetails()` return `(missions_list, research_list)`. Each research
entry is `(agentID, researchFieldTypeID, pointsPerDay, currentPoints, level,
quality, stationID)`: the two point values are Float, the other fields are Int,
and quality is zero. The bound `GetInfoServiceDetails()` includes a `research`
service with eligible `skills` and `researchData` (`None` or field ID, points
and points per day). Bound `DoAction` presents field selection, one/all
purchase and cancellation confirmation.

After a purchase the server sends `OnDatacoreBought(charID, agentID, newBalance)`,
where `newBalance` is the post-debit wallet balance as a Float.
Research starts, purchases and cancellations send `OnAgentMissionChange` with
`agentID = None`, causing a full journal refresh rather than appending duplicate
research entries through the client's partial refresh.

Ordinary missions and existing epic-arc offers price their rewards once, when
the offer is written: Negotiation raises the ISK amount, and the issuing agent's
division skill raises the LP amount. Both are floored and saved as whole gross
amounts. Accepting or completing never re-prices the offer; existing offers keep
their saved amounts. Corporation taxes are deducted from the saved gross rewards
at completion under the existing terms. Social and effective boosters are read
when completion is prepared and multiply only positive standing gains; standing
penalties and item rewards are unchanged.

Epic-arc availability follows the selected character's active missions and unlocked progress; replay support is unchanged. The QA mission-selection tool is unavailable and receives no candidates.
Bound `WarpToLocation(locationType, locationNumber, warpRange, fleet, referringAgentID, formation)` consumes the sixth positional argument as the same formation settings only when `fleet` is true. Accepted kill-mission sites and station-agent homebases keep their existing destination rules; a space agent's `agenthomebase` resolves to its persistent scene entity.

Bound `WarpToAgentInSpace()` accepts no arguments and does not require an active mission. Unbound, unknown or station-agent requests, docked pilots, missing active ships and cross-system requests are refused explicitly. It persists and publishes the space-agent entity before requesting ordinary in-system warp, with the real entity radius and zero requested extra range. The existing warp distance, disruption and bubble rules apply; the call neither teleports nor performs fleet warp.

`GetSolarSystemOfAgent(agentID)` uses the static agent or space-agent projection. Bound `GetAgentLocationWrap` and dialogue return a coordinate location for space agents: `locationID` and `solarsystemID` are the solar system, `locationType` is `agenthomebase`, `typeID` identifies a solar system, `coords` contains the persistent position, and `agentID`/`shipTypeID` identify the agent and its actual static type. Journal homebase bookmarks use the same entity item ID, ship type, solar system and coordinates. Station location behavior is unchanged.

The startup space-agent projection validates type, solar system and any type dogma agent identity. Scene members with the same system, dungeon and spawn point share one committed anchor and deterministic non-overlapping offsets outside celestial surfaces. Concurrent creation and cold system loading retain the winning entity IDs and positions. These IDs use the existing item sequence but have no inventory row; publication occurs only after commit.

Unbound `GetCompletedCareerAgentIDs(agentIDs)` requires an authenticated selected character and exactly one list or tuple of positive integer IDs. It deduplicates those IDs and returns an integer-keyed dictionary mapping every requested ID to Boolean `False`; malformed input raises `UserError`. This is a compatibility answer for the client's career-agent cache. No career-completion table or mission-chain execution is implied.

## Mailing lists

| service | method | status | handler file |
|---|---|---|---|
| mailingListsMgr | Create | handled | `crates/social/src/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | Join | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | GetInfo | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | GetJoinedLists | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | GetMembers | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | GetSettings | handled | `crates/social/src/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | GetWelcomeMail | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | Leave | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | Delete | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | KickMembers | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SetMembersMuted | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SetMembersOperator | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SetMembersClear | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SetEntitiesAccess | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | ClearEntityAccess | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SetDefaultAccess | handled | `crates/social/src/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SaveWelcomeMail | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | SendWelcomeMail | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailingListsMgr | ClearWelcomeMail | handled | `crates/space-sim/src/services/mail/mailing_lists_mgr.rs` |
| mailMgr | SendMail | handled | `crates/social/src/mail/mail_mgr.rs` |
| mailMgr | MarkAsReadByList | handled | `crates/space-sim/src/services/mail/mail_mgr.rs` |
| mailMgr | MarkAsUnreadByList | handled | `crates/space-sim/src/services/mail/mail_mgr.rs` |
| mailMgr | MoveToTrashByList | handled | `crates/space-sim/src/services/mail/mail_mgr.rs` |

`Create(name, defaultAccess, defaultMemberAccess, cost)` and
`SetDefaultAccess(listID, defaultAccess, defaultMemberAccess, mailCost)` accept
nonnegative exact-cent ISK fees within the personal wallet cap. `GetSettings`
returns the actual `cost` alongside access settings. Only the owner sets fees;
owners and operators send without charge. Other senders pay the owner's personal
wallet atomically with delivery, using the existing bilateral transfer journal
type and the list ID as reference. No ownership-transfer method is invented.

## Skills

| service | method | status | handler file |
|---|---|---|---|
| dogmaIM | InjectSkillIntoBrain | handled | `crates/space-sim/src/services/skills/books.rs` |
| skillHandler | CharStartTrainingSkill | handled | `crates/space-sim/src/services/skills/books.rs` |
| skillHandler | SaveNewQueue | handled | `crates/space-sim/src/services/skills/training.rs` |
| skillHandler | PurchaseSkills | handled | `crates/space-sim/src/services/skills/purchase.rs` |
| skillHandler | HandleSkillRapidLicences | handled | `crates/space-sim/src/services/skills/rapid_licences.rs` |
| nonDiminishingInjectionMgr | GetAvailableNonDiminishingInjections | handled | `crates/space-sim/src/services/skills/non_diminishing_injection_mgr.rs` |

Plain `InjectSkillIntoBrain` consumes an accessible published skill book and learns the skill at level zero without checking prerequisites. `CharStartTrainingSkill` uses the same injection transaction, then validates the resulting level-one queue entry through `SaveNewQueue`; unmet prerequisites return the native queue refusal and roll back the book, skill, history and queue changes. The bound skill handler returns the bought type IDs in request order and sends the same committed skill updates as skillbook injection. Each charged direct skill purchase writes a wallet journal entry in the same transaction; free skills write no entry. Skills in the client's hidden skill groups cannot be bought.

`GetAvailableNonDiminishingInjections` reads the selected character's active injector credits and returns zero without a database read when no character is selected. The client caches the result and updates it from injector notifications.

`HandleSkillRapidLicences(itemID, licenceID, isFirst, isLast, isActive)` accepts exactly five positional arguments: two integer IDs and three native booleans. Only published licences loaded at startup are accepted. Preview validates a personally owned stack in the current station hangar or piloted ship cargo, projects current training, and advances a connection-local virtual skill snapshot. Continuations must match that stack and cannot exceed its initial quantity. Preview writes nothing, reserves nothing, and is discarded on the last item, exhaustion, invalid input, activation or disconnect.

Each activation independently consumes one item and atomically grants the full prerequisite closure, records skill history, removes satisfied queue entries, and refunds overlapping SP from explicit targets only, including partial-level SP. Higher existing SP and levels are preserved. The first/last flags never determine economic authority. Alpha characters receive the complete grant; the returned restriction flag reports levels above their race's Alpha caps, without extra refunds or global fitting-policy changes. Committed item, skill, queue, brain and free-SP notifications use the existing post-commit settlement path. Interrupted stacks retain each completed grant and leave all unconsumed items available.

The dedicated `tests-skills` exact scenario `services::skills::rapid_licences::tests::rapid_licences_real_stack_cancel_confirm_and_interrupted_prefix` covers preview cancellation, a two-item confirmed stack, partial-SP and explicit-only refunds, Alpha grants, and a three-item preview interrupted after one activation followed by a type-mismatch refusal. It compares durable skills, free SP, items, wallet, queue and history with an operation-before oracle and checks all delivered skill/item/free-SP/queue notices plus the internal brain-refresh command. The optional `RAPID_LICENCES_CAPTURE_DIR`, `RAPID_LICENCES_CAPTURE_RUN`, and `RAPID_LICENCES_CAPTURE_SOURCE` select retained production/expectation envelopes (`skill-rapid-licences-production-capture-v1` / `skill-rapid-licences-expectations-v1`); the source JSON supplies `base_sha`, `head_sha`, `dirty`, `wip_summary`, and `producer_command`. The test hashes its actual executable. `RAPID_LICENCES_CAPTURE_PARENT`, when present, must be the actual direct parent process receipt, not the child's identity. The independent oracle is frozen to a new file before dispatch, and partial raw results are saved before assertions. These service-boundary captures do not claim a graphical-client run or execution of internal brain commands by a native consumer.

## Multi-character training

| service | method | status | handler file |
|---|---|---|---|
| userSvc | GetUpdatedMultiCharacterTraining | fixed | `crates/space-sim/src/services/fixed.rs` |
| userSvc | ActivateMultiTraining | fixed | `crates/space-sim/src/services/fixed.rs` |
| userSvc | ActivateSoulboundMultiTraining | fixed | `crates/space-sim/src/services/fixed.rs` |

Each character has an independent skill queue. The training window receives an empty list; both item and soulbound activation are refused without consuming anything. Cache invalidation only acknowledges the request.

## Account and platform boundaries

| service | method | status | handler | answer |
|---|---|---|---|---|
| subscriptionMgr | KickAlphaUsersOnTheSameComputer | out-of-scope | no handler | unhandled |
| userSvc | InvalidateMultiCharacterTrainingCache | fixed | `crates/space-sim/src/services/fixed.rs` | None acknowledgement |
| userSvc | GetSessionPlaytimeMinutes | out-of-scope | no handler | unhandled |
| userSvc | ActivateRenameCard | fixed | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | ActivateCharacterReSculpt | fixed | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | ReverseRedeem | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | ReportISKSpammer | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | CastUpvote | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | CastDownvote | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | ReportBot | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| userSvc | CreateRedeemTokenQA | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| communityTrackMgr | change_qa_mode | out-of-scope | `crates/space-sim/src/services/fixed.rs` | CustomNotify refusal |
| characterEnergyMgr | GetMyEnergyState | out-of-scope | no handler | unhandled |
| userSvc | GetUserToken | out-of-scope | no handler | unhandled |
| userSvc | GetUserName | out-of-scope | no handler | unhandled |
| userSvc | GetCreateDate | out-of-scope | no handler | unhandled |
| communityTrackMgr | get_instance_attributes_public | out-of-scope | no handler | unhandled |
| infoGatheringMgr | LogInfoEventsFromClient | out-of-scope | no handler | unhandled |

The same-computer clone check is gated by `monolithconfig.enabled('kick_alpha_users_on_same_computer')`; the server's global configuration does not supply this key, and the client defaults it to false when no other source overrides it. Regional playtime is used by Korean addiction warning login and splash paths; the server sends no country code, so those paths are not enabled. Both calls remain unhandled if forced. Account actions, reporting, votes and QA writes are refused without persisting anything. Energy state, identity, creation date and community track attributes require real data and are not fabricated. Information gathering is disabled by `GetStateAndConfig`; the client sends telemetry only when enabled, and the server does not enable it. A forced telemetry call is unhandled.

## Market

| service | method | status | handler file |
|---|---|---|---|
| marketProxy | PlaceBuyOrder | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | BuyMultipleItems | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | PlaceMultiSellOrder | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | PlacePlexSellOrder | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | ModifyCharOrder | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | ModifyPlexCharOrder | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | CancelCharOrder | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetOrders | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetPlexOrders | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetStationAsks | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetSystemAsks | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetRegionBest | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | StartupCheck | compatibility, no-op | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetCharEscrow | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetPlexBest | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetPlexHistory | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetHistoryForManyTypeIDs | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetOldPriceHistory | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetNewPriceHistory | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetPlexOldPriceHistory | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetPlexNewPriceHistory | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | CharGetTransactions | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | CorpGetTransactions | handled, division-gated | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetCharOrders | handled | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetCorporationOrders | handled, division-gated | `crates/space-sim/src/services/market/market_proxy.rs` |
| marketProxy | GetMarketOrderHistory | handled | `crates/space-sim/src/services/market/market_proxy.rs` |

PLEX orders and quotes use the player-only global book; other types use regional books. Shared placement, cancellation, orders, escrow, transaction and history reads include the applicable PLEX scope. Shared ask and best-price queries include global PLEX quotes. `ModifyCharOrder` refuses global PLEX orders; `ModifyPlexCharOrder` refuses regional orders. Corporate market queries use current division read authority; wallet selection remains in the existing account service.

## Expert systems

| service | method | status | handler file |
|---|---|---|---|
| expertSystemMgr | GetMyExpertSystems | handled | `crates/space-sim/src/services/expert_systems.rs` |
| expertSystemMgr | ConsumeExpertSystem | handled | `crates/space-sim/src/services/expert_systems.rs` |
| expertSystemMgr | RemoveMyExpertSystem | handled | `crates/space-sim/src/services/expert_systems.rs` |

The installed expert systems are returned by type ID with their install and expiry times as FILETIME. Consuming takes an item ID and removing a type ID; both return `None` once the change is saved, and otherwise refuse with a message and change nothing. Every change sends `OnExpertSystemsUpdated` with the full set.
The RPC adapter delegates to `crates/space-sim/src/services/skills/expert_systems.rs` for inventory and live-recipient integration, with installation and renewal business in `crates/social/src/skills/expert_systems.rs`. Alpha and Omega accounts use the same item, slot and renewal rules. A renewal retains the original installation time and adds the definition's duration to the previous expiry. Expiry removes the virtual grants through the shared skill timeline and refreshes already-loaded dogma; it does not rewrite trained skills or skill points.

## Store purchases

| service | method | status | handler file |
|---|---|---|---|
| storeManager | get_categories | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | get_products | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | get_offers | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | get_offer_states | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | get_offer_groups | fixed | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | buy_offer | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | free_to_get | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | set_offer_purchased | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| vaultManager | get_account_balance | handled | `crates/space-sim/src/services/store/vault_manager.rs` |
| userSvc | GetRedeemTokens | handled | `crates/space-sim/src/services/store/user_svc.rs` |
| userSvc | ClaimRedeemTokens | handled | `crates/space-sim/src/services/store/user_svc.rs` |

The expert system category carries the `expert system` tag. A paid offer delivers consumable items through the redeeming queue; renewing an expert system means buying the same item again and consuming it. The server checks the price and quantity of every paid purchase and saves all of its changes together; the queue and PLEX balance notifications follow the commit, and an offline gift recipient finds the token at the next login. `get_offer_groups` returns an empty list. `set_offer_purchased`, which marks a period offer as bought before an external payment, is refused with a message and changes nothing.

## PLEX vault

The account's own PLEX vault history is served through the public gateway by `crates/space-sim/src/gateway/plex.rs`. Every request acts on the authenticated account only; there is no account selection and no corporation vault.

| service | method | status | handler file |
|---|---|---|---|
| `eve_public.plex.vault.api` | `BalanceRequest` | handled | `crates/space-sim/src/gateway/plex.rs` |
| `eve_public.plex.vault.transaction.api` | `GetAllLoggedForUserRequest` | handled | `crates/space-sim/src/gateway/plex.rs` |
| `eve_public.plex.vault.transaction.api` | `GetLogRequest` | handled | `crates/space-sim/src/gateway/plex.rs` |
| `eve_public.plex.vault.transaction.api` | `GetStatisticsRequest` | handled | `crates/space-sim/src/gateway/plex.rs` |

The internal opening baseline is never reported: `GetLogRequest` answers 404 for a missing, foreign or opening identifier, and a transaction's invoice is always reported unavailable rather than fabricated. `GetStatisticsRequest` returns one unclassified entry with positive income, negative expenses and a count that includes zero-amount rows, or an empty list and the Unix epoch when the account has no logged transactions. Each committed vault change also emits `BalanceChangedNotice` to the account's user target, best-effort after commit with no durable replay; the existing Macho `OnAurumChangeFromVgs` remains the actual balance refresh. This registers only these four requests and that notice; every other call keeps its existing answer or unclaimed handling.

## Clone grade

| service | method | status | handler file |
|---|---|---|---|
| subscriptionMgr | GetCloneGrade | handled | `crates/social/src/subscriptions/subscription_mgr.rs` |
| subscriptionMgr | GetSubscriptionTime | handled | `crates/social/src/subscriptions/subscription_mgr.rs` |
| loginRewardFacilities | get_my_clone_grade | handled | `crates/space-sim/src/services/store/login_reward_facilities.rs` |
| alphaInjectorMgr | GetNextAvailableInjection | handled | `crates/space-sim/src/services/subscriptions/alpha_injector_mgr.rs` |

The client asks for the grade with and without the grace period through the same call, so both answers include the grace period. The subscription time is the Omega end date in Unix nanoseconds: zero for Alpha, and 31 December 2100 for Omega with no end date. The Alpha injector query returns when the selected character can next use a daily Alpha injector, as a FILETIME, or zero if it never has.

### Alpha skill and brain contracts

`skillHandler.GetSkills()` returns grade-effective `CharacterSkillEntry` objects:
the trained level is capped to the race's Alpha allowance, and a lapsed level's
displayed trained SP is projected to that cap's threshold. Partial SP below the
cap remains visible. `GetAllSkills()` instead returns the original trained
level/SP, including dormant skills. Neither read rewrites training. Both retain
active expert-system virtual grants, which can exceed an Alpha cap.

`skillHandler.SaveNewQueue(queue, activate=True)` returns `None` on success.
Activating an Alpha queue raises the original client `UserError` names
`SkillInQueueRequiresOmegaCloneState` for a level above its race's cap, or
`SkillInQueueOverAlphaSpTrainingSize` when current trained SP plus the queue's
additional SP exceeds 5,000,000. `activate=False` saves a paused queue without
either activation restriction. Virtual expert grants do not count as trained SP.

The effective projection also supplies fitting prerequisites and the passive
effects in `OnServerBrainUpdated`. The notification retains the production
versioned `(version, blue-marshal-bytes)` brain data; grade changes reconcile
online modules and refresh skill/brain state only after commit. Expired Omega
grace becomes Alpha through the same authority; new accounts still default to
unlimited Omega.

Focused source-only integration scenarios live under
`services::tests::alpha_clone` in the `tests-skills` domain. Their journal uses
the real root dispatcher and the production brain emitter's outgoing marshal
arguments, not invented transport packets. The separate original Python 2/blue
consumer checks `CharacterSkillEntry`, `BrainEffect` and `UserError`; its presence
does not claim execution, TCP delivery, GUI refresh or a functioning live cache.
See [Limitations](limitations.md) for the explicit **Blocked** live-cache boundary
and the unsupported multi-login, industry-tax and high-level-agent policies.

## Player structure directory

| service | method | status | handler file |
|---|---|---|---|
| structureDirectory | GetMyCharacterStructures | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetMyCorporationStructures | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetStructureMapData | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetMyDockableStructures | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetSolarSystemsWithBeacons | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetNearbyJumpBridges | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetJumpBridgesWithMyAccess | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | GetStructureDescription | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureDirectory | SetStructureDescription | fixed | `crates/space-sim/src/services/structure_directory.rs` |
| structureSettings | CharacterHasSetting | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureSettings | CharacterHasService | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureSettings | CharacterGetService | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureSettings | CharacterCheckService | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDeployment | RenameStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDeployment | Unanchor | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDeployment | CancelUnanchor | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDeployment | Anchor | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDeliveries | Deliver | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureControl | TakeControl | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureControl | ReleaseControl | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureControl | GetStructurePilot | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureJumpBridgeMgr | GetJbStructureDestination | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureJumpBridgeMgr | GetLinkedStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDocking | Undock | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureDocking | Dock | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureVulnerability | UpdateReinforceTimesFromClient | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureCargoDelivery | DropOffItems | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureAssetSafety | MoveEjectTimeGM | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureAssetSafety | GetStructuresICanDeliverTo | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureAssetSafety | MoveSafetyWrapToStructure | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureAssetSafety | MovePersonalAssetsToSafety | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureAssetSafety | MoveCorpAssetsToSafety | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureAssetSafety | GetWrapNames | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureCynoBeaconMgr | CmdBridgeToStructureBeacon | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureCynoBeaconMgr | CmdGroupJumpToStructureBeacon | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureProfiles | GetProfiles | fixed | `crates/space-sim/src/services/fixed.rs` |
| structureProfiles | CreateProfile | fixed | `crates/space-sim/src/services/fixed.rs` |

Player structures are unavailable. Directory and profile reads expose empty compatibility state; deployment, asset movement, control, docking and structure travel are explicitly refused. The market's multi-buy window lists only NPC stations.

## Jump clones

| service | method | status | handler file |
|---|---|---|---|
| home_station | self_destruct_clone | handled | `crates/space-sim/src/services/character/home_station.rs` |
| jumpCloneSvc | GetCloneState | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | GetStationCloneState | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | GetPriceForClone | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | ValidateInstallJumpClone | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | InstallCloneInStation | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | CloneJump | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | DestroyInstalledClone | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | SetJumpCloneName | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | ResetLastCloneJumpTime | handled | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | GetShipCloneState | fixed | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | GetNumClonesInPilotsStructure | fixed | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |
| jumpCloneSvc | InstallCloneInStructure | fixed | `crates/space-sim/src/services/clones/jump_clone_svc.rs` |

`GetCloneState` and `GetStationCloneState` read character state, stored clones and implants from one read-only repeatable-read transaction. These reads do not request the character row lock used by clone mutations.

Station clones keep their own implants. `home_station.self_destruct_clone` takes no positional arguments and no business keyword arguments, answers `None`, and reports refusals through ordinary notification text. Ship clone bays and player structures are not implemented yet: the ship clone state is empty, the structure clone count is zero, and installing a clone in a structure is refused with a message.

## Inventory

| service | method | status | handler file |
|---|---|---|---|
| invbroker | GetContainerContents | handled | `crates/space-sim/src/services/inventory/reads.rs` |
| invbroker | ValidateItemListCanBeOpened | handled | `crates/space-sim/src/services/inventory/reads.rs` |
| invbroker | GetDamageForCrystals | handled | `crates/space-sim/src/services/inventory/inv_broker.rs` |
| invbroker | SetLabel | handled | `crates/space-sim/src/services/inventory/inv_broker.rs` |
| invbroker | TrashItems | handled | `crates/space-sim/src/services/inventory/inv_broker.rs` |
| invbroker | WithdrawPlexFromVault | handled | `crates/space-sim/src/services/inventory/plex.rs` |
| invbroker | DepositPlexToVault | handled | `crates/space-sim/src/services/inventory/plex.rs` |
| invbroker | AssembleCargoContainer | handled (ordinary, secure and audit-log secure containers) | `crates/space-sim/src/services/fitting/ship.rs` |
| invInventory | HasExistingPasswordSet, SetPassword, EnterPassword | handled (secure and audit-log secure containers) | `crates/space-sim/src/services/inventory/secure.rs` |
| invInventory | ALSCConfigGet, ALSCConfigSet, ALSCLockItems, ALSCUnlockItems, ALSCLogGet | handled | `crates/space-sim/src/services/inventory/audit.rs` |
| invInventory | RetrievePassword | refused without side effects | `crates/space-sim/src/services/inventory/audit.rs` |
| invInventory | GetPriceForItems | out-of-scope | `crates/space-sim/src/services/fixed.rs` |
| invInventory | StripFitting | handled | `crates/space-sim/src/services/inventory/fitting.rs` |
| invInventory | FitFitting | handled | `crates/space-sim/src/services/inventory/fitting.rs` |
| ship | FitShips | handled | `crates/space-sim/src/services/fitting/multi_fit.rs` |
| invInventory | ListSoulBound | handled | `crates/space-sim/src/services/inventory/inv_inventory.rs` |
| invInventory | QABound, QAUnBound | handled (GM only) | `crates/space-sim/src/services/inventory/gm.rs` |
| soulBound | UnbindItems | handled | `crates/space-sim/src/services/soul_bound/unbinding.rs` |
| soulBound | GetIndustryJobSoulBoundFilterState, SetIndustryJobSoulBoundFilterState | handled | `crates/space-sim/src/services/soul_bound/soul_bound.rs` |

`StripFitting` and `FitFitting` apply only to the caller's own assembled noncapsule ship in
its hangar at the current NPC station; the bound object is that ship, not an
arbitrary item ID. `StripFitting()` moves every ordinary fitting-slot module
and its loaded charge into the same station hangar and keeps rigs, subsystems,
hidden modifiers, cargo and every other bay; an unstrippable type, custody or
reservation violation, or a cargo overflow the stripped hull would leave
refuses the whole operation before any change, and hull insurance, assembly
and damage are untouched. `FitFitting(shipID, shipTypeID, itemsByType,
locationID, keyval, cargoItemsByType, fitRigs)` must be bound to the active
ship and applies a deterministic delta against the current fit: satisfied slots
and bay quantities are credited, mismatched ordinary-slot occupants are
unfitted under the same rules, a demanded subsystem map replaces the
installed combination only as one complete legal set, and a mismatched
installed rig is refused on ordinary hulls or replaced losslessly on a
modular hull, and candidate item
IDs are re-proven but never authoritative. The call returns the aggregated
`(typeID, quantity)` shortage pairs the client lists as missing. A legal stock shortage commits the reachable
partial fit; any structural, custody, reservation, capacity or quantity error
rolls the whole request back unchanged.

`ship.FitShips` accepts the client's named ship type, fitting KeyVal, hull and equipment source locations, cargo demands, rig choice, name, count and service-life preference. It requires an NPC station fitting service and current ownership or corporation take authority. Ships are processed in order, one transaction each, without changing the pilot's active ship. Success returns `None`; a shortage before current-hull assembly returns `(missing_pairs, None)`, while an explicitly permitted skill/capacity partial returns `(missing_pairs, failedShipID)` with valid state committed. Earlier ships remain committed; real database errors roll back the current ship and propagate. Acquired but uninstalled material from a permitted partial remains in the personal station hangar. Rigs selected for cargo are not also fitted, fighters use the fighter bay, and ice/implants are cargo rather than pilot injection. `preferLowServiceLife` prioritizes eligible lower-remaining-life stock, breaking ties by item ID; depleted stock is excluded.

`beyonce.GetContainerExpiryDate(itemID)` returns a secure container's existing
deployment expiry as a FILETIME integer from the resident actor. It requires an
online pilot's live ship and the matching current-system bound park; the target
must be a non-free secure deployment that has not been terminally released.
Anchoring, anchored and unanchoring states are readable by other pilots too.
This public metadata read does not check a container password or grant inventory
access, perform SQL, renew expiry or change the deployment's lifecycle.

`ALSCConfigGet()` reads the configuration mask; `ALSCConfigSet(newconfig)` accepts bits 0-4 and requires configuration-password and owner or corporation EquipmentConfig authority. General-password bits 1, 2, 4 and 8 gate opening and inventory access, locking, unlocking and log viewing respectively; bit 16 locks newly added direct children. The client receives the native general/configuration password challenges. Lock/unlock changes eligible direct-child flags; locked children cannot be removed, moved, destroyed, repackaged or released to space, and a nonempty container cannot be destroyed or repackaged. Corporation office/hangar operations also require the relevant hangar rights; corporation deployment, recovery and anchor/lift require EquipmentConfig.

`ALSCLogGet(fromDate, fromLogID, forward)` returns at most 50 records using the date and log ID cursor in the requested direction. Records expose `logID`, `logDate`, `inventoryMgrLocationID`, `locationID`, `flagID`, `actorID`, `actionID`, `status`, `arg1` and `arg2`. Mutations and their audit entries commit together; failed password entries are recorded as failures. `RetrievePassword(which)` returns a client-readable refusal without effects because salted password hashes are not reversible. `GetPriceForItems` remains refused.

Secure cargo-container password calls are bound to the actual inventory. `HasExistingPasswordSet(which)` returns a Bool; `SetPassword(which, old, new)` and `EnterPassword(which, password)` return None after durable changes. Kinds are general (1) and configuration (2). The client's inventory retry challenges the first unmet secure ancestor, including an already-bound nested inventory. Credentials never leave the server; only revision-, owner- and session-bound grants authorize subsequent operations. `ship.Scoop(objectID[, password])` uses the same authority and the native `ShpScoopSecureCC` retry. `invbroker.AssembleCargoContainer(itemID, None, 0.0)` performs real first assembly and initializes secure protection in that transaction; already assembled assets with missing records still refuse access. `dogmaIM.Activate(itemID, effectAnchorDrop/effectAnchorLift)` accepts the numeric IDs sent by the anchor menu as well as the existing effect-name route. The retained content package supplies secure lifetime and fallback security policy. Passwords and durable phase deadlines survive cold restoration; stale grants and unknown protection do not authorize.

Both reads require the current station or solar-system broker binding and recheck current access. `GetContainerContents(itemID, dockableLocationID[, solarSystemID])` accepts two or three positional arguments; the optional system may be `None`. The supplied location and system must match the resolved root. It returns direct inventory DBRows, including native tuple-keyed loaded charge rows only for a fully authorized ship; shared-bay access alone does not expose private fittings or charges. An owned assembled ship or container can be inspected remotely at its supported station or system root. Corporation custody requires current scoped query authority, and shared access uses current grants and reachability.

`ValidateItemListCanBeOpened` accepts one list or tuple of canonical inventory DBRows, compares their identity snapshots with current items and local opening access, and returns invalid item IDs. Malformed rows or calls receive a typed refusal rather than an invalid-ID list. These reads do not write items or load or reconcile fittings.

Shared inventory DBRows encode `categoryID` as a signed 32-bit field and
`quantity` as signed 64-bit `I8`. Virtual `stacksize` and `singleton`
declarations and their negative quantity conventions are unchanged.

`charFittingMgr.SaveManyFittings` accepts ordinary wire integers for fitting
quantities, validates the entire batch and saves it in one transaction; a
refusal leaves no partial batch. No `SingleSave` method is added.

`WithdrawPlexFromVault` preserves `(quantity, stationID, "VaultToMarket", FLAG_HANGAR)`. Ordinary five-argument withdrawal uses `(quantity, destinationItemID, "VaultToInventory", locationFlag, None)` for the current NPC-station personal hangar or a legal owned assembled ship's personal hold. Docked ships must be at the same NPC station; in space the ship must be currently piloted. Existing hold admission, capacity and live-cargo settlement apply. Direct trade uses `(quantity, tradeID, "VaultToDirectTrade", None, otherCharacterID)`, not a station ID or hangar flag: both actual participants must be online and docked at the open trade's station. The vault ledger debit and physical trade custody commit together, reset acceptance, prime the counterpart and refresh the existing timeout. The completion event follows the response and carries the created item ID and returned reference. Completion delivers to the counterpart's station hangar; abort, timeout or interruption returns physical PLEX to its original station hangar without refunding the vault. Deposits remain personal NPC-station hangar only. Structures and corporation/shared custody are refused.

### Instance soul bindings

Bindings are sparse persistent item-instance state, not the permanent type-list
trade restriction. Startup loads the default unbinding material and per-type
overrides into the SDE; requests never read static tables. The global capability
`soul_bound_system_unbind_enabled=1` exposes paid unbinding.

The authorized bound inventory's `ListSoulBound(flag=None)` returns a **list** of
`KeyVal(itemID, bound=1, ownerID)`, including an empty list when no visible item is
bound. It uses ordinary inventory visibility and does not expose foreign private
holds. `QABound(itemID)` and `QAUnBound(itemID)` take one exact positive integer,
empty keywords, a selected character and the GM login role. They operate through
the inventory moniker of the item's current station or active ship. A committed
change sends only the binding owner's private
`OnSoulBoundChanged(KeyVal(itemID, bound, ownerID))`; unbinding uses `bound=0`.
`OnSoulBoundItemIconChanged` remains a client-local event.

`soulBound.UnbindItems(bound_items=[itemID, ...],
offer_items=[(itemID, quantity), ...])` accepts keyword lists and returns `None`.
The pilot must be docked, own the targets and their bindings, and have the
unassembled, available target stacks at the current station. Materials come
from permitted current hangar or ship inventory. Costs multiply each rule by
the target's whole stack quantity and aggregate by material type. Offered
quantities are upper bounds, not prices: only the aggregate cost is consumed,
leaving overoffered material untouched. Duplicate or overlapping inputs,
insufficient materials, reserved items and invalid custody refuse the whole
batch without partial debit, unbinding or notifications. A repeated successful
request refuses rather than charging again.

`GetIndustryJobSoulBoundFilterState()` returns the character's persistent Bool,
default `False`. `SetIndustryJobSoulBoundFilterState(bool)` returns `None`, accepts
only a Bool, and emits no extra notification. False excludes bound input
materials from both industry availability and installation; true permits only
the installer's bindings, never laundering them into corporation-owned jobs.
Bound materials or a bound blueprint make the installed job's output owner
persistent, so delivery does not infer it from already-consumed inputs.

Split stacks copy their binding; merge and StackAll partition by exact binding
owner, including the distinct unbound identity. Ownership changes inspect the
complete container or ship tree, including loaded and pending charges. Direct
trade, contract escrow and requested-item delivery, and market sales cannot
transfer a character's binding to another owner. Allowed same-owner industry,
reprocessing, compression and ordinary crate rewards inherit it, separately from
ordinary output stacks. Loaded ammunition and recovered probes retain their
binding through their existing custody and snapshot boundaries. Removing an
instance binding never removes a permanent type restriction.

## Repairable ships and service life

These calls require a selected character. Recovery selections use `{groupID: [memberID]}`: duplicate members are collapsed, every group and member is authorized as a batch, and empty member lists are legal. Successful recovery writes return `None` and send the corresponding notification after commit.

| service | method and arguments | result |
|---|---|---|
| repairableShipMgr | `CallRequested()` | `None`; `OnRepairableShipResponsed` contains one owned active snapshot, including an empty snapshot |
| repairableShipMgr | `CallDeliveryPurchased(selection)` | `None`; `OnDeliveryStarted` with persisted delivery and withdrawal deadlines |
| repairableShipMgr | `CallAbortRequested(selection)` | `None`; `OnAbortStarted` names selected abandoned members |
| repairableShipMgr | `CallItemsWithdrawalRequested(selection)` | `None`; `OnItemsWithdrawn` maps members to new inventory IDs |
| repairableShipMgr | `GetBatchDestinationSolarSystem({groupID: (stationID, structureID)})` | `{groupID: (solarSystemID, destinationID)}`; empty input returns `{}`, structures are refused |
| repairableShipMgr | `OnDisassemble(itemIDs, sourceID, outputOwnerID, outputLocationID, outputFlagID)` | list of consumed inventory IDs |
| repairableShipMgr | `OnRefurbishment(itemRows, {componentTypeID: count})` | `{originalRow: newDamage}` |
| repairableShipMgr | `GetServiceLifeDamage(itemID)` | damage for an owned, escrow-beneficiary or otherwise authorized item |
| invInventory | `ListServiceLifeDamage([flag])` | item-ID-to-damage map for the authorized bound inventory listing |
| charMgr | `ListServiceLifeDamage([flag=None])` | item-ID-to-damage map for the caller's assets; requires the caller's `(characterID, 10002)` binding and a missing or `None` flag |

Loss produces `OnAddRecoveryGroup`; together with the four recovery notifications above these carry descriptor-backed protobuf text. First withdrawal also sends `OnItemChange`; service-life changes use `OnItemServiceLifeDamageChanged` with integer item IDs. Instance binding queries and notifications are documented in [Instance soul bindings](#instance-soul-bindings).

Purchase calculates each member's whole-ISK charge using the `last_service_life` value sent to the client: `share = abs(last_service_life - (maxLife - currentDamage)) / maxLife`, then `trunc(max(base, average) * quantity * estPricePercentage * share)`, the client's own order of operations, so the charge equals the window amount when both hold the same prices, and checked-adds the results. Dynamic items use their source type for price and components. Prices come from the startup-loaded server retail dataset, not a quote, cache or token supplied by the client. A client process can retain an older displayed price after the server capture changes; restart the client to refresh it. Logout or character switching does not guarantee refresh, and the server does not charge according to the stale display.

Payment, debit and journal, member transitions and member jobs commit atomically; replay preserves deadlines without another charge. Abort is atomic, unpaid and before expiry only; it cannot refund paid members. Withdrawal uses the frozen home station and the persisted half-open delivery window, including a delivering member whose delivery time has passed. Its first success creates a new inventory ID and retains eligible metadata; replay sends only the withdrawal notification without inventory, sequence, wallet or job writes. Payment, delivery and withdrawal deadlines survive restart and concurrent or late execution has one winner.

Disassembly requires a docked reachable source and personal or corporate take and output authority. Duplicate IDs, assembled or active items, service-life damage, exclusions, reservations and industry occupation are refused. Component yield is `floor(maxLife / restore) * quantity` with checked arithmetic, deposited as real quantities, not ore reprocessing. Refurbishment reloads native rows by ID, rejects duplicate IDs and negative or excessive counts, and allocates in damage-then-ID order; partial use is allowed and only actually used components are consumed.

## Dynamic items

`dynamicItemService` uses startup-loaded mutation definitions and persistent item provenance. Mutating calls require a selected character and apply consumption, state changes and queued notifications in one inventory transaction.

| method and arguments | result |
|---|---|
| `GetDynamicItemInfo(itemID)` | KeyVal with `itemID`, `typeID`, `sourceTypeID`, `mutatorTypeID`, raw `modifiers`, effective `attributes` and Float `damaged` |
| `CreateDynamicItem(mutatorID, sourceID)` | new item ID; ordinary definitions only |
| `CreateRoguelikeDynamicItem(mutatorID, sourceID, inputItemIDs, ensureGoodAttributes)` | new item ID; fusion definitions only |
| `RenewDynamicItem(targetItemID, {materialItemID: quantity})` | `None`; reactivates the existing item |
| `EraseDynamicAttributes(targetItemID, eraserItemID)` | `None`; restores the source type on the existing item |

Fusion accepts up to four additional slots. Repeated stack IDs count once per slot for both quantity and meta level; dogma meta level takes precedence over the type's meta level. The distinct guaranteed attribute list must match the definition's exact count and eligibility. Guaranteed draws stay in the favorable subinterval according to attribute polarity, including inverted endpoints. Ordinary creation cannot bypass fusion inputs. Every consumed participant contributes to the existing soul-binding inheritance.

`damaged` is exactly Float `1.0` when mutation is disabled and `0.0` otherwise; it is not hull damage. Info and fitting derive effective values from the same stored raw factors and current pilot skills, with level zero when unpiloted. For raw factor `r`, favorable deviation uses `1 + (r - 1) * (1 + level * goodBonus / 100)`; unfavorable deviation uses `1 + (r - 1) * max(0, 1 - level * badBonus / 100)`. Bonuses and polarity come from startup data. Disabled mutation uses source bases while preserving independent hull, armor, shield and capacitor condition. This scaling is server policy.

Loss that increases service-life damage disables retained mutation in the loss transaction. Recovery withdrawal preserves provenance, factors and disabled state under the new inventory ID; only the recovery beneficiary can read escrowed provenance. Refurbishment and normal repair do not clear disabled state. Renewal requires a docked, reachable, unequipped, service-life-pristine disabled target; positive personal-hangar material quantities must total the definition's exact renewal quantity and match its mutator type. Active repeats refuse without charging. Renewal preserves identity, raw factors and unrelated condition.

Erasure consumes one clearing item, preserves the target's identity, owner, location, flag and singleton state, and restores its source type. It deletes mutation provenance, factors and mutation-owned overrides, not independent condition or binding. Fitted, online and deployed targets are refused. `OnItemChange` includes the old result type; mutation changes send `OnDynamicItemDamagedChange`, and newly inherited bindings use `OnSoulBoundChanged`, after commit.

## Crates

| service | method | status | handler file |
|---|---|---|---|
| crateService | PeekInsideCrate | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | PeekInsideFixedCrate | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | CustomGetLootFromFixedCrate | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | GetCrate | fixed | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | GetCrateLocation | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | OpenCrate | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | CustomOpenCrate | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | ClaimLootFromCrateStack | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | ClaimLoot | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | ClaimSkillBundle | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| crateService | ClaimFitting | handled | `crates/space-sim/src/services/crates/crate_service.rs` |
| skillHandler | GetSkillBundleInfo | handled | `crates/space-sim/src/services/skills/skill_handler.rs` |
| storeManager | can_purchase_offer | handled | `crates/space-sim/src/services/store/store_manager.rs` |
| storeManager | is_offer_purchasable | handled | `crates/space-sim/src/services/store/store_manager.rs` |

The three preview calls return the crate's contents as `(typeID, quantity, None)` entries and change nothing; a preview of a crate item needs the same ownership, corporation hangar role and reachability as moving it. `GetCrate` returns an empty list. `OpenCrate` opens one ordinary direct-list crate. `ClaimLootFromCrateStack` opens up to 30 from one stack, all or nothing, and returns `(opened, requested)`; a larger stack opens 30 per call. Rewards are created immediately in the opener's personal hangar at the current station when docked, or in the active ship's cargo in space; the operation is refused if the cargo lacks room. A corporation-owned crate requires hangar Take permission and its rewards go to the opener. Source consumption, reward creation and receipts commit together, followed by notifications.

`GetCrateLocation(itemID)` checks the same source authorization and eligibility as opening, including complete choice catalogues, and returns the current reward destination without changing or reserving anything. Opening independently rechecks the current session and inventory.

`CustomOpenCrate(itemID, selectedLootTypeID)` accepts exactly two positive integers and, while docked, atomically consumes one crate and immediately deposits only the selected entry from a complete, consistent `fixedCustomLootItems` catalogue. It returns `[(itemID, selectedLootTypeID, quantity)]` with the actual reward item ID and authoritative quantity. Missing, unknown or extra arguments are refused without asset changes; ordinary and batch opening cannot select choices. A bound source or soulbound selected entry produces a reward bound through the normal instance binding authority. Fibers retain those binding constraints; boosters use the existing brain path and its skill, real cutoff, slot, duration and effect rules. An expired booster can be refused on use.

Opening requests are durably keyed by authenticated character, session and call. Replaying the same key and arguments returns the saved result without consuming or notifying again, even after source deletion; a reused key with different arguments is refused, and a different call consumes normally.

`ClaimLoot(itemID, destinationID, destinationFlagID)` confirms the receipt recorded at opening only for the character who opened the crate and the exact destination. Repeats succeed, even after the reward is used or merged; the call never creates or moves items or sends notifications, and is not required to receive ordinary rewards. The store checks answer no for an unknown offer or a daily gift already claimed today. Complete choice crates may be offered when published, traded and backed by a retail average; purchase rechecks the definition, and the resulting redeem token delivers the physical crate before it can be opened.

Special rewards follow the original caller's `GetCrateLocation` → `OpenCrate` → `ClaimFitting(crateID, fittingID)` / `ClaimSkillBundle(crateID, skillBundleID)` sequence. Opening consumes the source and retains authorized special entitlements; a claim spends one entitlement together with its real asset or skill changes. Claims return `None`, reject unauthorized or exhausted entitlements, and do not recreate the consumed source. Fitting metadata is a four-tuple `(name, icon, ship_type_id, insurance)`; skill metadata is a two-tuple `(name, icon)`. Both use explicit server-authored definitions and refuse unlisted IDs. Native decoding and original consumer execution require separate recorded validation.

## In-space compression and batch loot abandonment

| service | method | status | answer |
|---|---|---|---|
| inSpaceCompressionMgr | SetAutoCompressionEnabled(moduleItemID, enabled) | handled | Validate the current pilot's online fitted compression module; set the actor-local switch and return `None` |
| beyonce | CmdAbandonLoot(itemIDs) | handled | Authorize the entire deduplicated mixed transient/persistent batch before any abandonment; return `None` |

An enabled switch can precede module activation. Automatic compression requires an active eligible module and the input type's static compression rule. Existing mining, mining-drone delivery and Add/MultiAdd transactions carry the conversion; enabling an already-active module may also compress eligible existing cargo during that explicit request. No compression poller or independent recurring transaction is added. Departure, module removal and restart clear preferences; station/structure compression stays unsupported. Item notifications preserve the native three-argument `OnItemChange(item, change, location)` ABI. Source availability is not proof of an executed native-client scenario.

## Item compatibility

| service | method | status | handler file |
|---|---|---|---|
| encodedItems | DecodeItem | fixed | `crates/space-sim/src/services/fixed.rs` |
| itemLocking | GetItemsByLocation | handled | `crates/space-sim/src/services/corps/item_locking.rs` |
| itemLocking | GetLockedItemLocations | handled | `crates/space-sim/src/services/corps/item_locking.rs` |

Encoded-item decoding is deferred and currently returns an explicit refusal without consuming or changing the item. Locked-item queries return actual corporation locks, not temporary vote reservations.

## Single-track login campaigns

| service | method | status | handler file |
|---|---|---|---|
| loginCampaignManager | get_client_campaign_state | fixed | `crates/space-sim/src/services/fixed.rs` |
| loginCampaignManager | claim_reward | fixed | `crates/space-sim/src/services/fixed.rs` |

Single-track login campaigns are not open. Both the campaign-state query and claim request return None, meaning no campaign and no reward claimed. Seasonal login campaigns use their separate implementation and are unchanged.

## Seasonal and activity compatibility

| service | method | status | handler file | answer or closed gate |
|---|---|---|---|---|
| seasonManager | get_season_data_for_character | fixed | `crates/space-sim/src/services/fixed.rs` | None; no active season or progress |
| seasonManager | get_character_progress_by_character_id | deferred-no-handler | no handler | No active season and no change notification producer |
| seasonManager | select_season | deferred-no-handler | no handler | No season selection without season data |
| seasonManager | get_challenge | deferred-no-handler | no handler | No active challenge widgets |
| seasonManager | get_max_active_challenges | deferred-no-handler | no handler | No active challenge widgets |
| seasonManager | challenge_is_dormant | deferred-no-handler | no handler | No challenge progress |
| seasonManager | get_challenge_expiration_date | deferred-no-handler | no handler | No challenge timer |
| seasonManager | get_season_end_time | deferred-no-handler | no handler | Season Agency content is not visible |
| seasonManager | get_loot_table_by_typeID | deferred-no-handler | no handler | No next seasonal goal |
| seasonManager | fill_up_and_return_challenges_for_character | deferred-no-handler | no handler | No active challenge recovery |
| seasonManager | claim_challenge_rewards | deferred-no-handler | no handler | No challenge claim controls |
| seasonManager | claim_goal_reward | deferred-no-handler | no handler | No goal reward icon |
| seasonManager | process_client_event | deferred-no-handler | no handler | Event processing requires an active season |
| seasonManager | reload_fsd_data | fixed | `crates/space-sim/src/services/fixed.rs` | Refusal; no data reload or notification |
| battlepassSeasonMgr | CallSeasonDataRequested | fixed | `crates/space-sim/src/services/fixed.rs` | None acknowledgement only |
| battlepassSeasonMgr | CallCompleted | deferred-no-handler | no handler | No loaded quest interface |
| battlepassSeasonMgr | CallRewardClaimed | deferred-no-handler | no handler | No loaded season reward interface |
| battlepassSeasonMgr | CallExtraGachaRewardClaimed | deferred-no-handler | no handler | No loaded extra reward interface |
| battlepassSeasonMgr | CallQAFinishMission | deferred-no-handler | no handler | Its QA control requires the loaded progress widget |
| milestoneMgr | ProcessCharacterLogon | fixed | `crates/space-sim/src/services/fixed.rs` | None; no timer notification |
| milestoneMgr | ClaimRewards | deferred-no-handler | no handler | No milestone timer or claim widget |
| rewardMgr | GetDelayedRewardsByGroupIDs | fixed | `crates/space-sim/src/services/fixed.rs` | Empty dictionary for requested groups |
| bluebirdIndustryMgr | RedeemTicket | fixed | `crates/space-sim/src/services/fixed.rs` | Refusal; no item consumed or reward granted |
| activityMgr | GetActivityBadgeStatuses | fixed | `crates/space-sim/src/services/fixed.rs` | Empty list |
| activityMgr | ActivitySeen | fixed | `crates/space-sim/src/services/fixed.rs` | None; does not persist a seen state |

The battlepass request acknowledgement does not deliver an empty protobuf and does not set the loaded flag; no season data notification is sent. Activity popup preferences use their existing independent implementation.

## Paid and external platform boundaries

These boundaries do not implement paid services. The inactive NES state is neither completed nor skipped. The client gates cloud and monetization requests using missing configuration keys; local overrides are unsupported. Raffle QA and the inventory ticket menu remain reachable and are refused. No offers, rewards, cloud notifications or payment backend are supplied. The legacy `cache.Rowset` boundary is listed in the platform tooling table above.

| service | method | status | handler | answer or boundary |
|---|---|---|---|---|
| nes_intro | get_nes_intro_state | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Fixed compatibility: native UNSET (0), inactive |
| nes_intro | skip_nes_intro | out-of-scope | no handler | UNSET closes the remote skip gate |
| contextualOfferMgr | TrackOfferDelivered | out-of-scope | no handler | External offer telemetry; unhandled |
| contextualOfferMgr | TrackOfferSeen | out-of-scope | no handler | External offer telemetry; unhandled |
| contextualOfferMgr | TrackOfferBuyPress | out-of-scope | no handler | External offer telemetry; unhandled |
| contextualOfferMgr | TrackOfferClosed | out-of-scope | no handler | External offer telemetry; unhandled |
| contextualOfferMgr | TrackOfferPurchased | out-of-scope | no handler | External offer telemetry; unhandled |
| contextualOfferMgr | TrackOfferPurchasedSeen | out-of-scope | no handler | External offer telemetry; unhandled |
| raffleMgr | QA_SeedRaffles | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Fixed compatibility refusal; no test generation |
| monetizationMgr | CallOfferRequested | out-of-scope | no handler | Missing recommendation gate; unhandled |
| monetizationMgr | CallOfferClicked | out-of-scope | no handler | External banner click; unhandled |
| monetizationMgr | CallRequested | out-of-scope | no handler | Missing activity-type gates; unhandled |
| monetizationMgr | CallActivityEntryRewardClaimed | out-of-scope | no handler | No activity content or reward interface |
| gachaMgr | InjectTickets | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Fixed compatibility refusal; no item consumed or delayed success |
| cloudComputingMgr | CallCloudComputingOpened | out-of-scope | no handler | Missing cloud gate; unhandled |
| cloudComputingMgr | CallAddShipClicked | out-of-scope | no handler | Missing cloud gate; unhandled |
| cloudComputingMgr | CallRemoveShipClicked | out-of-scope | no handler | Missing cloud gate; unhandled |
| cloudComputingMgr | CallRemoveAllShipsClicked | out-of-scope | no handler | Missing cloud gate; unhandled |
| monetizationMgr | CallUserRequested | out-of-scope | `crates/space-sim/src/services/fixed.rs` | Existing fixed compatibility ACK only; no user data response or notification |

## Corporation projects

The gateway serves `goal` Get, GetCapacity, Create, Close, Delete and SetCurrentProgress, and `corporationgoal` GetActive, GetInactive, GetMineWithRewards, GetMyContributorSummaryForGoal, GetContributorSummariesForGoal and RedeemMyRewards.

Notices are `goal` Created, Deleted, Closed, Completed and Progressed; `corporationgoal` Expired and Redeemed; and `goal.contribution` Contributed. Progressed carries absolute public progress. Contributed preserves timestamp, contributor, goal, previous progress and current progress; Contributed and Redeemed are private to the accepted actor, and Redeemed reports contribution units. Closed, Completed and Expired also reach legitimate retained earned-right holders in addition to current corporation recipients, without duplicates. Historical private deltas are not replayed.

### Freelance projects

The `eve_public.freelance.project.api` request kernel handles Close, Commit, Create, GetAllBroadcasted, GetAllActiveForCorporation, GetAllActive, GetCommitLimits, GetAllCommitted, GetCreationPrices, GetCreationLimits, GetAllInactive, GetParticipationDetails, GetStats, Get, GetForManager, GetAllUnredeemed, Kick, RedeemReward and Resign. The contribution-method definition API handles GetAllLatest and GetAllLatestWithinMajor with actual retained semantic versions and 200/304/404 behavior. The itemdelivery API handles Deliver and GetStatus against real durable escrow. Content dispatch uses `gateway/freelance_projects` and the shared typed project operations.

Get includes the complete stored project and the caller's separate participation state, progress and unredeemed units. GetForManager rechecks current corporation management authority before exposing ACL details. GetStats omits unauthorized records and leaves `redacted` empty. GetCommitLimits returns the per-project participant limit; the personal skill curve is enforced by Commit, not substituted into that response. Creation prices expose daily base and per-location broadcasting rates rather than total quote costs.

The thirteen produced notices are project Created, Completed, Closed, Expired, Progressed, ParticipantContributed, ParticipantRewardRedeemed, ParticipantKicked, ParticipantAdded, ParticipantRemoved and AclDeleted, and itemdelivery ContributionSucceeded and ContributionFailed. Created is manager-only within the owning corporation. Contribution, claim, kick and delivery notices are character-private; public progress and participation notices use authorized managers and persisted participants. ACL deletion invalidates existing project dependencies and queues its notices with the canonical deletion transaction. Reconnect queries recover snapshots without replaying historical private updates.


## Corporations, alliances and owner lookup

| service | method | status | handler file |
|---|---|---|---|
| voteManager | CanViewVotes | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | CanRunForCEO | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | GetVoteCasesByCorporation | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | GetVoteCase | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | GetVoteCaseOptions | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | GetVotes | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | InsertVoteCase | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | InsertVote | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | GetCorpSanctionedActions | handled | `crates/space-sim/src/services/corps/votes.rs` |
| voteManager | ActivateSanctionedAction | handled | `crates/space-sim/src/services/corps/votes.rs` |
| corpRegistry | InsertApplication | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | InsertInvitation | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMyApplications | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetApplications | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMyOldApplications | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetOldApplications | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateApplicationOffer | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetCorpWelcomeMail | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | SetCorpWelcomeMail | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateCorporationAbilities | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | AddCorporation | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetEveOwners | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMember | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMembersPaged | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMembersByIds | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMemberIDsByQuery | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMemberTrackingInfo | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetMemberTrackingInfoSimple | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateMember | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateMembers | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | ExecuteActions | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetTitles | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateTitle | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateTitles | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | DeleteTitle | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | CanLeaveCurrentCorporation | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | CanBeKickedOut | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | KickOutMember | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | KickOutMembers | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetPendingAutoKicks | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetNumberOfPotentialCEOs | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | ResignFromCEO | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | GetInfoWindowDataForChar | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateCorporation | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateDivisionNames | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | UpdateLogo | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | SetAccountKey | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpRegistry | CreateAlliance | handled | `crates/space-sim/src/services/corps/alliance_corp_registry.rs` |
| corpRegistry | GetSuggestedAllianceShortNames | handled | `crates/space-sim/src/services/corps/alliance_corp_registry.rs` |
| corpRegistry | ApplyToJoinAlliance | handled | `crates/space-sim/src/services/corps/alliance_corp_registry.rs` |
| corpRegistry | GetAllianceApplications | handled | `crates/space-sim/src/services/corps/alliance_corp_registry.rs` |
| corpRegistry | DeleteAllianceApplication | handled | `crates/space-sim/src/services/corps/alliance_corp_registry.rs` |
| officeManager | GetMyCorporationsOffices | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | GetCorporationsWithOffices | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | GetEmptyOfficeCount | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | GetPriceQuote | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | RentOffice | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | UnrentOffice | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | PrimeOfficeItem | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | HasCorpImpoundedItems | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | GetImpoundReleasePrice | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | GetItemsFromImpound | handled | `crates/space-sim/src/services/offices.rs` |
| officeManager | TrashImpoundedOffice | handled | `crates/space-sim/src/services/offices.rs` |
| billMgr | GetCorporationBills | handled | `crates/space-sim/src/services/bills.rs` |
| billMgr | GetCorporationBillsReceivable | handled | `crates/space-sim/src/services/bills.rs` |
| billMgr | PayCorporationBill | handled | `crates/space-sim/src/services/bills.rs` |
| billMgr | CharPayBill | handled | `crates/space-sim/src/services/bills.rs` |
| billMgr | GetAutomaticPaySettings | handled | `crates/space-sim/src/services/bills.rs` |
| billMgr | SendAutomaticPaySettings | handled | `crates/space-sim/src/services/bills.rs` |
| corpmgr | GetAssetInventory | handled | `crates/space-sim/src/services/universe/corpmgr.rs` |
| corpmgr | GetAssetInventoryForLocation | handled | `crates/space-sim/src/services/universe/corpmgr.rs` |
| corpmgr | SearchAssets | handled | `crates/space-sim/src/services/universe/corpmgr.rs` |
| blueprintManager | GetLimits | handled | `crates/space-sim/src/services/fitting/blueprint_manager.rs` |
| blueprintManager | GetBlueprintDataByOwner | handled | `crates/space-sim/src/services/fitting/blueprint_manager.rs` |
| blueprintManager | GetBlueprintData | handled | `crates/space-sim/src/services/fitting/blueprint_manager.rs` |
| allianceRegistry | GetBills | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetBillsReceivable | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetBillBalance | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | PayBill | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| corpmgr | AuditMember | handled | `crates/space-sim/src/services/universe/corpmgr.rs` |
| allianceRegistry | GetApplications | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | UpdateApplication | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GMForceAcceptApplication | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetAlliance | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetAlliancePublicInfo | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetRankedAlliances | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetAllianceMembers | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetEmploymentRecord | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetMembers | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | DeclareExecutorSupport, DeleteMember, UpdateAlliance | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetRelationships, SetRelationship, DeleteRelationship | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetBills, GetBillsReceivable, GetBillBalance, PayBill | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| allianceRegistry | GetDaysInAlliance, GetAllianceMembersOlderThan | handled | `crates/space-sim/src/services/alliances/alliance_registry.rs` |
| lookupSvc | LookupEvePlayerCharacters | handled | `crates/space-sim/src/services/lookup_svc.rs` |
| lookupSvc | LookupOwners | handled | `crates/space-sim/src/services/lookup_svc.rs` |
| lookupSvc | LookupPCOwners | handled | `crates/space-sim/src/services/lookup_svc.rs` |
| lookupSvc | LookupWarableCorporationsOrAlliances | handled | `crates/space-sim/src/services/lookup_svc.rs` |
| lookupSvc | LookupNoneNPCAccountOwners | fixed | `crates/space-sim/src/services/fixed.rs` |
| lookupSvc | LookupKnownLocationsByGroup | fixed | `crates/space-sim/src/services/fixed.rs` |
| lookupSvc | LookupLocationsByGroup | fixed | `crates/space-sim/src/services/fixed.rs` |
| lookupSvc | LookupCharacters | fixed | `crates/space-sim/src/services/fixed.rs` |
| lookupSvc | LookupCorporations | fixed | `crates/space-sim/src/services/fixed.rs` |
| lookupSvc | LookupFactions | fixed | `crates/space-sim/src/services/fixed.rs` |

Alliance age queries are unbound: `GetDaysInAlliance(allianceID, corporationID)` returns integer completed days of current continuous membership, and `GetAllianceMembersOlderThan(allianceID, minDays)` returns corporation IDs meeting that age. Prior membership does not carry across a departure/rejoin. Executor support uses one current corporation per vote, not pilot population. Alliance manual bills accept `billID` and `fromAccountKey`; all authority comes from current database membership and executor identity.

### Organization communications and member services

| service | methods | status | implementation |
|---|---|---|---|
| corpRegistry, allianceRegistry | GetBulletins, AddBulletin, DeleteBulletin, UpdateBulletinOrder | handled | `crates/social/src/orgs/bulletins.rs` |
| corpRegistry | GetCorporateContacts, AddCorporateContact, EditCorporateContact, RemoveCorporateContacts, EditContactsRelationshipID | handled | `crates/social/src/orgs/contacts.rs` |
| allianceRegistry | GetAllianceContacts, AddAllianceContact, EditAllianceContact, RemoveAllianceContacts, EditContactsRelationshipID | handled | `crates/social/src/orgs/contacts.rs` |
| corpRegistry, allianceRegistry | GetLabels, CreateLabel, EditLabel, DeleteLabel, AssignLabels, RemoveLabels | handled | `crates/social/src/orgs/labels.rs` |
| corpRegistry | DoesCorpRestrictCorpMails, RegisterNewCorpMailRestrictionSettings | handled | `crates/social/src/corps/corp_registry/mail_settings.rs` |
| mailMgr | SendMail, including corporation and alliance recipients | handled | `crates/social/src/mail/delivery.rs` |
| calendarMgr | CreateCorporationEvent, EditCorporationEvent, CreateAllianceEvent, EditAllianceEvent, DeleteEvent | handled | `crates/social/src/calendar/calendar_mgr.rs` |
| calendarMgr | SendEventResponse, GetResponsesForCharacter, GetResponsesToEvent | handled | `crates/social/src/calendar/calendar_mgr.rs` |
| calendarProxy | GetEventList, GetEventDetails | handled | `crates/social/src/calendar/calendar_proxy.rs` |
| standingMgr | GetCorpStandings, GetStandingCompositions | handled | `crates/social/src/standings/standing_mgr.rs` |
| corporationSvc | CreateMedal, SetMedalStatus, GetAllCorpMedals, GetRecipientsOfMedal, GetMedalDetails, GiveMedalToCharacters, GetMedalsReceived | handled | `crates/social/src/corps/medals.rs` |
| corpRecProxy | GetRecruitmentAdsForCorporation, GetRecruitmentAdsByCorpID, GetRecruitmentAd, GetRecruiters, SearchCorpAds, CreateRecruitmentAd, UpdateRecruitmentAd, DeleteRecruitmentAd | handled | `crates/social/src/corps/corp_rec_proxy.rs` |
| corpRegistry | GetAggressionSettings, RegisterNewAggressionSettings | handled | `crates/space-sim/src/services/corps/corp_registry.rs` |
| corpmgr | GetAggressionSettings, GetAggressionSettingsForCorps | handled | `crates/space-sim/src/services/universe/corpmgr.rs` |
| corpStationMgr | MoveCorpHQHere | handled | `crates/social/src/corps/corp_station_mgr.rs` |
| XMPP MUC `muc#admin` | affiliation get/set for character, corporation and alliance subjects | handled | `crates/space-sim/src/chat/` and `services/chat/` |
| XMPP MUC `muc#owner` and join presence | room password set/change/clear and password admission | handled | `crates/space-sim/src/chat/` and `services/chat/` |
| XmppChatMgr | GMMute, GMUnmute | handled | `crates/space-sim/src/services/chat/gm_moderation.rs` |
| mailMgr | PokePlayerAboutChatMsgGm | handled | `crates/space-sim/src/services/mail/gm_poke.rs` |

Corporation and alliance registries share one organization mechanism. Bulletin edits and ordering guard the owner and observed edit date. Label allocation is serialized per owner; deleting a label clears contact masks in the same transaction. `OnOrganizationContactsUpdated` carries real relationship and mask changes, not a fabricated label-definition invalidation event.

MUC owner configuration consumes `muc#roomconfig_passwordprotectedroom` and
`muc#roomconfig_roomsecret`; joining supplies the secret under the MUC `x/password`
element. Missing or wrong credentials return standard `not-authorized` without
admission. Affiliation IQs use `reason` values `character`, `corporation` or
`alliance`; personal explicit affiliation overrides corporation, then alliance,
then the room default. A personal voice-only `none` row inherits organization
affiliation. Current membership changes affect the same shared authority.

### Personal contact labels

`charMgr` handles `GetLabels`, `CreateLabel(name, color=None)`,
`EditLabel(labelID, name=None, color=None)`, `DeleteLabel(labelID)`,
`AssignLabels(contactIDs, labelMask)` and `RemoveLabels(contactIDs, labelMask)`
in `crates/social/src/character/contact_labels.rs`. The selected character is
the owner; no caller-supplied owner can select another character's definitions
or contacts. `GetLabels` returns `{labelID: KeyVal(labelID, name, color)}`;
creation returns the allocated `labelID`, a power of two in bits 0 through 62.
`GetContactList` reads actual personal `labelMask` values. Assign/remove affect
only existing contacts of that owner, and deletion clears the deleted bit from
that owner's contact masks in the same transaction.

The shared contact-label convention trims names, refuses blank names or names
longer than 40 UTF-16 code units, and permits at most 63 labels per owner.
Creation rejects case-insensitive duplicate names; renaming rejects exact
duplicate names, matching the respective client checks. A color is absent or
an integer from 0 through 17. Unknown label bits and invalid IDs are refused.
Omitted edit fields preserve their stored values; definitions and masks are
durable rather than fixed empty compatibility replies.

### Corporation-owned access groups

`ownerGroupManager` retains its existing RPCs in
`crates/social/src/access_groups/owner_group_manager.rs`; there is no separate
corporation-group creation RPC. `GetMyGroups`, `GetGroup`, `GetGroupsMany`,
`GetMembers` and `GetMembersForMultipleGroups` expose the live player's
corporation's default group, ensuring it idempotently when needed. Its
`creatorID` equals the corporation ID and its display name is the corporation
name. CEO/director administration and ordinary membership come from the
current non-deleted roster and effective roles, not stored explicit members.
Departures and leadership changes affect the next authority check even if a
client retains an old group cache.

The server refuses `AddMembers`, `DeleteMembers`, `UpdateMembershipTypes`,
`UpdateName`, `UpdateDescription` and `Delete` on corporation-owned groups.
`GetGroupLogs` returns an empty list. The shared membership resolver applies
the same live authority to shared bookmark-folder roles, Skyhook access and
the workforce policies used by Mercenary Dens. Den storage remains owner-only;
immutable group policy does not add structure ACLs.

### Corporation dividends

`corpRegistry.PayoutDividend(payShareholders, payoutAmount)` routes through
`crates/social/src/corps/corp_registry/dispatch.rs` and
`crates/social/src/corps/dividends.rs`. True/1 selects shareholder weights;
false/0 selects equal weights for every current non-deleted corporation member,
including offline members. Both modes require the active CEO and master-wallet
Take authority, serialize against corporation governance and retain
operation-ID receipts. Shareholder allocation excludes the issuer itself and
keeps its established per-recipient cent-flooring semantics. Member allocation
uses exact integer cents, floors independently per member and refuses an empty
roster or a sub-cent allocation. Only the actual distributed sum is debited;
the remainder stays in the master wallet.

The debit, credits, recipient receipts, wallet-journal rows and dividend
notifications are one transaction. Refusals roll back all of them, and
replaying a completed operation does not repeat payment or notifications.
Journal reference type 38 identifies dividends: the corporation is `ownerID1`,
bank owner 2 is `ownerID2` for the master debit, and each recipient is
`ownerID2` for its credit. `account.GetTransactions` exposes the journal through
the ordinary authorized account reader. Live pushes follow commit and do not
constitute guaranteed delivery to a disconnected client.

Nonzero personal recipients receive stored notification type 23 in group 3,
with YAML fields `isMembers` (true for equal-member payouts, false for
shareholder payouts), `corpID` and the actual `amount`. The after-commit
`OnNotificationReceived` uses the shared notification path. A corporation
shareholder does not receive a character notification, and zero-cent
shareholder allocations retain the existing no-credit/no-notification behavior.

### Organization mail and member services


Mail expands current organization membership once through the existing delivery mechanism. Alliance sending requires the sender's current member-corporation communications or director authority, not membership of the executor corporation. Corporation mail restrictions apply to both RPC and Lua sending. Leaving an organization removes future sending authority but preserves previously delivered private mailbox copies.

Calendar visibility and responses follow current membership, including when a former member retains an old session or response. Alliance management uses current executor-corporation authority; corporation event management uses current chat-manager authority. Organization ACLs retain their original subjects rather than member snapshots. Membership and ACL changes refresh occupants and speaking rights; a personal ban or effective temporary mute takes precedence, and an organization grant does not transfer channel ownership.

GM chat moderation requires the login's GM roles, not channel ownership. A timed GM mute independently overrides speaking rights to visitor, including the owner, without granting channel access. It covers persistent player/private rooms and active non-local system rooms; local and unknown rooms are refused. Durable expiry cannot clear a renewed mute before its new deadline. GM unmute leaves ordinary operator mutes and bans intact, and operator unmute leaves the GM mute intact. Poke requires the target to be online in the named channel and sends `OnCharacterPokedByGM(gmCharID, channelName)` only to that pilot; offline or absent targets are refused.

Corporation NPC standings and their compositions use one current-member query rule. The versioned `corporation_standings` content policy selects members with seven continuous days in the corporation and averages nonzero raw NPC standings. Departed members stop contributing immediately; diplomatic contacts and skill bonuses are not inputs. No eligible contributions produce an empty result rather than an invented standing.

Medals preserve ordered graphics, repeat awards and recipient-owned privacy. Creating or awarding a medal requires confirmation and charges the selected authorized corporation wallet atomically; a recipient may retain privacy control after leaving. Recruitment returns real advertisement rows and scored search pairs, honors optional and high-bit filters, charges the authorized corporation wallet, and removes departed recruiters through the existing membership transaction.

Friendly-fire reads return the client's `AggressionSettings` object, including pending changes and their deadline. Changes use current corporation authority, persist the configured waiting period and refresh resident combat-law state. Actual fire admission evaluates that state without a new per-cycle database query or timer; the default waiting period is 24 hours. NPC corporations expose a real disabled object and reject changes.

`MoveCorpHQHere` requires current director authority and a trusted ordinary-station location matching the station binding. It saves headquarters and queues corporation and member-session updates in the same transaction; delivery follows commit. It neither requires an office nor moves corporation assets; a stale station session after undocking cannot authorize the move.


## Search-word moderation

| service | method | status | handler file |
|---|---|---|---|
| bannedwords | check_search_words_allowed | handled | `crates/space-sim/src/services/bannedwords.rs` |

Search-word checks use the captured retail moderation rules. Missing rules and unsupported or failing regular expressions refuse the request rather than bypassing moderation. Resource Wars channel creation has no handler: its instance gate is closed and the channel lifecycle is not modeled.

## Ship SKINs

| service | method | status | handler file |
|---|---|---|---|
| shipCosmeticsMgr | ApplySkinToShip | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | GiveSkin | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | GMExpireSkinLicense | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | RemoveSkin | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | ActivateSkinLicense | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | ActivateStructureSkinR | out-of-scope | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | GetFirstPartySkinData | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | GetLicencedSkins | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |
| shipCosmeticsMgr | GetLicencedSkinsForShipType | handled | `crates/space-sim/src/services/ship_cosmetics_mgr.rs` |

The handled calls cover ordinary first-party non-single-use licenses and compatible ships, subject to ownership, reachability, regional and role checks where applicable. Structure activation is deferred and explicitly refused without consumption, not declared permanently unsupported. GML administration is current-character only.

| gateway payload | kind | status | handler file |
|---|---|---|---|
| `eve_public.cosmetic.ship.api.GetRequest` | request | handled | `crates/space-sim/src/gateway/ship_cosmetics.rs` |
| `eve_public.cosmetic.ship.api.GetAllInBubbleRequest` | request | handled | `crates/space-sim/src/gateway/ship_cosmetics.rs` |
| `eve_public.cosmetic.ship.api.SetNotice` | notice | handled | `crates/space-sim/src/gateway/ship_cosmetics.rs` |
| `eve_public.cosmetic.ship.api.SetAllInBubbleNotice` | notice | handled | `crates/space-sim/src/gateway/ship_cosmetics.rs` |

Get returns 200 with explicit `no_skin` for a valid unskinned ship, 404 with no payload for an absent or invisible ship, and 500 for a missing actor or location. GetAll returns 200 with an empty `states` list for an empty valid scope. SetAll carries the repeated field `state`, not GetAll's `states`. Snapshots and post-commit updates use the same visibility facts as reads, including cloak visibility.

## Personal skill plans

| Gateway request | Handler |
|---|---|
| `eve_public.character.skill.plan.CreateRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.GetAllRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.GetRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.GetSharedRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.GetActiveRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.SetActiveRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.DeleteRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.SetNameRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.SetDescriptionRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.SetSkillRequirementsRequest` | `gateway/skill_plans/personal.rs` |
| `eve_public.character.skill.plan.milestone.GetAllRequest` | `gateway/skill_plans/personal_milestones.rs` |
| `eve_public.character.skill.plan.milestone.CreateRequest` | `gateway/skill_plans/personal_milestones.rs` |
| `eve_public.character.skill.plan.milestone.DeleteRequest` | `gateway/skill_plans/personal_milestones.rs` |
| `eve_public.character.skill.plan.milestone.SetDescriptionRequest` | `gateway/skill_plans/personal_milestones.rs` |

Shared plan lookup returns an absent plan when the definition is missing. The active response always contains a UUID, including sixteen zero bytes when tracking is cancelled. Certified tracking uses a static numeric plan ID encoded as a UUID. Milestone `SetDescription` is supported by the protocol; the current client has no known UI sender.

## Corporation skill plans

Current members of a live player corporation read its plans. Writes also require the global skill-plan manager role bit, including for a CEO or Director; a title grant counts only when titles are not blocked, and grantable or location-scoped bits do not. An NPC corporation is ordinary membership and has no plans, so its reads are empty and its writes are refused. A malformed request is 400, an absent or invisible plan is 404, and a failed permission, content or quota check is 412.

| Gateway request | Handler |
|---|---|
| `eve_public.corporation.skill.plan.GetAllRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.GetRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.GetSharedRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.CreateRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.DeleteRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.SetNameRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.SetDescriptionRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.SetSkillRequirementsRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.SetCategoryRequest` | `gateway/skill_plans/corporation.rs` |
| `eve_public.corporation.skill.plan.milestone.GetAllRequest` | `gateway/skill_plans/corporation_milestones.rs` |
| `eve_public.corporation.skill.plan.milestone.CreateRequest` | `gateway/skill_plans/corporation_milestones.rs` |
| `eve_public.corporation.skill.plan.milestone.DeleteRequest` | `gateway/skill_plans/corporation_milestones.rs` |
| `eve_public.corporation.skill.plan.milestone.SetDescriptionRequest` | `gateway/skill_plans/corporation_milestones.rs` |

The list returns summaries without skill requirements. Get returns the full attributes, and GetShared returns them only while the caller is a current member. A personal shared lookup never returns a corporation plan. A member copies one by creating a new personal plan and personal milestones; later corporation edits do not change that copy.

Each committed write publishes one corporation-targeted notice: `CreatedNotice`, `DeletedNotice`, `NameUpdatedNotice`, `DescriptionUpdatedNotice`, `SkillRequirementsUpdatedNotice`, `CategoryUpdatedNotice`, and milestone `CreatedNotice`, `DeletedNotice` and `DescriptionSetNotice`. Deleting a plan does not repeat a notice for each milestone. The writing application is excluded. The audience is the member set committed with the write, and one gate per corporation orders that write with its dispatch. Notices are not replayed. Login and a session corporation change reload the current corporation from the database; rebuilding the notice stream alone does not clear a client's cached plans.

## Gateway transport

| service | method | status | handler file |
|---|---|---|---|
| eve_public.gateway.Requests | Send | handled | `crates/space-sim/src/gateway/transport.rs` |
| eve_public.gateway.Notices | Consume | handled | `crates/space-sim/src/gateway/transport.rs` |
| eve_public.gateway.Events | Publish | handled | `crates/space-sim/src/gateway/transport.rs` |
| eve_public.gateway.Requests | Ping | handled | `crates/space-sim/src/gateway/transport.rs` |
| eve_public.gateway.Notices | Ping | handled | `crates/space-sim/src/gateway/transport.rs` |
| eve_public.gateway.Events | Ping | handled | `crates/space-sim/src/gateway/transport.rs` |

Gateway transport uses HTTP/2 gRPC; request routing is in `crates/space-sim/src/gateway/requests.rs`, and event handling is in `crates/space-sim/src/gateway/events.rs`. Unclaimed client events are ignored with debug logging; client completion messages do not grant progress or rewards. Notices use the native target oneof for application, user, character, corporation, alliance or solar system, matched against current identity; application identifiers are 16-byte UUIDs. Replaced, closed or slow stream generations are cleaned up without unregistering a replacement. Delivery is best-effort after commit, with no durable replay; reconnect and Get recover committed state. Ownership lookup is not token authentication, so the gateway needs a trusted network or authentication front door.
