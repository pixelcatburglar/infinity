//! GM slash commands (the `slash` service). Chat sends `/command args` here when the
//! session has a slash role (ROLE_GML | ROLE_LEGIONEER, chatSlashCmds); the client's
//! own svc.slash handles its local commands first and forwards the rest, and the GM
//! context menu sends `/tr me <itemID>`.
//!
//! `SlashCmd('/')` answers with the command list in a UserError's `reason`
//! (svc_slash.FetchRemoteCommandList evals what follows ': ').
//! Command results also reach the selected online character in a private system
//! conversation; offline replies are dropped. Autocomplete is silent, while
//! commands issued by menus echo their results like typed commands.
//! Wallet commands write exact values through the character and account DAOs to
//! `game.characters` and `game.accounts`; client wallet displays are clamped to
//! their protocol limits. Corporation ISK wallets and target writes are unsupported.
//! ISK wallet events retain exact balances and deltas; only client displays are capped.
//! `/addisk` accepts signed deltas; the other wallet commands remain nonnegative.
//! Loyalty commands write exact i64 balances to `game.lp_balances`; the corporation
//! EverMarks commands act on the caller's real database corporation as a loyalty
//! owner key, unrelated to the unsupported corporation ISK wallet.
//!
//! Type and celestial data come from the startup SDE snapshot; item positions,
//! per-item dogma base overrides and wallet balances come from game data.
//! Dogma overrides require singleton items; modules and hull-foreign attributes
//! have limited client display support. Unsupported commands return a slash error.
//! Space `/heal` commits fitted-module repair before guarded actor resource recovery;
//! a changed live target is reported as a module-only result.
//! `/suicide` takes no arguments and destroys the caller's current in-space
//! ship or capsule through the shared guarded loss path.
//! Teleports to live balls use the system actor's sampled position; stored positions remain unchanged.
//! Quoted arguments are grouped by the shared parser. Skill, item, NPC, social
//! and exploration commands delegate to their owning services and game data.
//! `/sysjunkclear` and `/testclear` permanently destroy live wreck and ordinary
//! container trees through the shared inventory lifecycle.
//! `/sigscan` and `/sigs` alias `/scanall` and `/sites`; `/overlayrefresh`
//! resends the caller's loaded scan overlay (the client drops stale sites)
//! without loading systems, generating sites or granting scan authorization.
//! Item creation accepts case-insensitive k/m/b/t quantity suffixes and exact
//! decimal fractions when the resulting total is a positive integer.
//! Durable job inspection and control use `game.jobs`; job payloads are not displayed.
//! `/where`, `/who`, `/wallet`, `/hangar` and `/version` are read-only: they
//! inspect the live session, the online pilot registry, exact balances, the
//! station hangar and the compile-time build identity without writing game
//! data. Stations have no name projection, so the hangar and location reports
//! name the station by ID. Listings are limited to 50 rows;
//! full help remains available. `/tr` resolves world/item/agent destinations,
//! names, coordinates, offsets and authorized bookmarks, and moves other
//! online pilots through their real owners or dynamic roots within one system.
//! Hit-chance diagnostics use live space snapshots.
//! Standing writes run through the shared mutation writer so each value, its
//! history row and the target notification commit in one transaction.
//! `/unfit` removes fitted high/mid/low slot modules (one, by ID/type/name, or
//! `all`); rigs and subsystems stay fitted and are refused when selected
//! directly.
//! `/dirt` inspects and rewrites persisted hull dirt timestamps through the
//! shared appearance service; `/killmark` and `/killmarks` do the same for
//! hull player-kill counts. A write commits before any live slim update.
//! `/announce` sends ephemeral game notifications to the online pilot snapshot.
//! `/shutdown` schedules, replaces, cancels or reports the in-memory planned shutdown.
//! `/allskins` grants a target the complete ordinary region-visible SKIN set
//! permanently in one transaction; the online target gets one activation
//! notice per changed SKIN, and a repeat grants nothing.
//! `/cwatch` and `/naughty` reach the shared Crimewatch control service: they
//! report or reset the caller's own combat timers, persist the caller's safety
//! preference and request the ordinary CONCORD response in high-sec. Clearing
//! timers preserves safety, security status, engagements and kill rights and
//! cancels a still-pending CONCORD response.
//! `/invu` reads or rewrites the caller's persistent NPC target-ignore flag on
//! `game.characters`; a committed change publishes to every loaded system
//! before the reply, so owned remote drones and future cold loads follow it.
//! `/effect` sends bounded private visual-effect previews to the caller's
//! current destiny observer from the shared catalogue; one-shot pulses can
//! never be stopped, and replies report sends, not rendered state.
//! `/loadsys` and `/loadallsys` preload public solar systems through the
//! shared world loader: the caller's current system plus its direct stargate
//! destinations, or the complete public static-map set. Neither takes
//! arguments; `/loadallsys` has no position or character requirement.
//! `/loadallsys` and the explicit strict-idle `/unloadallsys` require
//! performance-testing mode; unloading does not run automatically.
//! `/jetcan` moves a positive quantity from the caller's current cargo hold
//! into a new two-hour container through ordinary launch, without player cooldown.
//! `/dailygoals` bypasses general GM admission and uses persisted QA authority,
//! the isolated-account allowlist and the caller's real selected online character.

use infinity_service::call::{Call, CallError, CallResult, db_err, notify_error};
use infinity_service::sql_pattern::matches_pattern;
use crate::client::Client;
use infinity_core::consts::{CLIENT_MAX_ISK, CLIENT_MAX_SHORT_AMOUNT, FLAG_CARGO, FLAG_HANGAR, GM_ROLES};
use infinity_core::messages;
use marshal::Value;
use tracing::info;
mod args;
mod all_skins;
mod announce;
mod feedback;
mod dogma;
mod jobs;
mod effects;
mod skills;
mod items;
mod npc;
mod debris;
mod combat;
mod death;
mod social;
mod info;
mod wormholes;
mod expert_systems;
mod hitchance;
mod subscriptions;
mod transport;
mod appearance;
mod npc_control;
mod world;
mod crimewatch;
mod shutdown;
mod daily_goals;
mod character_profile;


/// `game_schema.sql`: character balance is numeric(36, 2).
const ISK_INTEGER_DIGITS: usize = 34;
/// `game_schema.sql`: character balance is numeric(36, 2).
const ISK_DECIMALS: usize = 2;
/// `game_schema.sql`: account PLEX balance is numeric(36, 0).
const PLEX_DIGITS: usize = 36;

/// Server design: maximum rows returned by a GM listing.
const LIST_ROW_LIMIT: usize = 50;

/// Server design: decimal radix for item quantity shorthand.
const QUANTITY_RADIX: i64 = 10;
/// Server design: item quantity shorthand multiplier for k.
const QUANTITY_KILO: i64 = 1_000;
/// Server design: item quantity shorthand multiplier for m.
const QUANTITY_MEGA: i64 = 1_000_000;
/// Server design: item quantity shorthand multiplier for b.
const QUANTITY_BILLION: i64 = 1_000_000_000;
/// Server design: item quantity shorthand multiplier for t.
const QUANTITY_TRILLION: i64 = 1_000_000_000_000;

const COMMANDS: &[(&str, &str)] = &[
    ("announce", messages::gm::GM_HELP_ANNOUNCE),
    ("dailygoals", messages::gm::GM_HELP_DAILY_GOALS),
    ("grantrename", messages::gm::character_profile::GM_HELP_GRANTRENAME),
    ("grantrecustomize", messages::gm::character_profile::GM_HELP_GRANTRECUSTOMIZE),
    ("tr", messages::gm::GM_HELP_TELEPORT),
    ("dock", messages::gm::GM_HELP_DOCK),
    ("solar", messages::gm::GM_HELP_SOLAR),
    ("tele", messages::gm::GM_HELP_TELE),
    ("wh", messages::gm::GM_HELP_WORMHOLE),
    ("wormhole", messages::gm::GM_HELP_WORMHOLE),
    ("scanall", messages::gm::GM_HELP_SCAN_ALL),
    ("sigscan", messages::gm::GM_HELP_SIGSCAN),
    ("sites", messages::gm::GM_HELP_SITES),
    ("sigs", messages::gm::GM_HELP_SIGS),
    ("overlayrefresh", messages::gm::GM_HELP_OVERLAY_REFRESH),
    ("create", messages::gm::GM_HELP_CREATE),
    ("createitem", messages::gm::GM_HELP_CREATE_ITEM),
    ("jetcan", messages::gm::GM_HELP_JETCAN),
    ("setisk", messages::gm::GM_HELP_SET_ISK),
    ("addisk", messages::gm::GM_HELP_ADD_ISK),
    ("setplex", messages::gm::GM_HELP_SET_PLEX),
    ("addplex", messages::gm::GM_HELP_ADD_PLEX),
    ("clonegrade", messages::gm::GM_HELP_CLONE_GRADE),
    ("heal", messages::gm::GM_HELP_HEAL),
    ("dirt", messages::gm::GM_HELP_DIRT),
    ("killmark", messages::gm::GM_HELP_KILLMARKS),
    ("killmarks", messages::gm::GM_HELP_KILLMARKS),
    ("dogma", messages::gm::GM_HELP_DOGMA),
    ("jobs", messages::scheduler::HELP),
    ("expertsystem", messages::gm::GM_HELP_EXPERT_SYSTEM),
    ("effects", messages::gm::GM_HELP_EFFECTS),
    ("effect", messages::gm::GM_HELP_EFFECT),
    ("hitchance", messages::gm::GM_HELP_HITCHANCE),
    ("giveskill", messages::gm::GM_HELP_GIVESKILL),
    ("allskills", messages::gm::GM_HELP_ALLSKILLS),
    ("allskins", messages::gm::GM_HELP_ALLSKINS),
    ("removeskill", messages::gm::GM_HELP_REMOVESKILL),
    ("givestarterskills", messages::gm::GM_HELP_GIVESTARTERSKILLS),
    ("backintime", messages::gm::GM_HELP_BACK_IN_TIME),
    ("setattr", messages::gm::GM_HELP_SETATTR),
    ("ship", messages::gm::GM_HELP_SHIP),
    ("spawn", messages::gm::GM_HELP_SPAWN),
    ("fit", messages::gm::GM_HELP_FIT),
    ("unload", messages::gm::GM_HELP_UNLOAD),
    ("unfit", messages::gm::GM_HELP_UNFIT),
    ("load", messages::gm::GM_HELP_LOAD),
    ("online", messages::gm::GM_HELP_ONLINE),
    ("iteminfo", messages::gm::GM_HELP_ITEMINFO),
    ("typeinfo", messages::gm::GM_HELP_TYPEINFO),
    ("entity", messages::gm::GM_HELP_ENTITY),
    ("npc", messages::gm::GM_HELP_NPC),
    ("npcclear", messages::gm::GM_HELP_NPCCLEAR),
    ("wreck", messages::gm::GM_HELP_WRECK),
    ("container", messages::gm::GM_HELP_CONTAINER),
    ("sysjunkclear", messages::gm::GM_HELP_SYSJUNKCLEAR),
    ("testclear", messages::gm::GM_HELP_TESTCLEAR),
    ("loadsys", messages::gm::GM_HELP_LOADSYS),
    ("loadallsys", messages::gm::GM_HELP_LOADALLSYS),
    ("unloadallsys", messages::gm::GM_HELP_UNLOADALLSYS),
    ("suicide", messages::gm::GM_HELP_SUICIDE),
    ("dmg", messages::gm::GM_HELP_DMG),
    ("invu", messages::gm::GM_HELP_INVU),
    ("cwatch", messages::gm::GM_HELP_CWATCH),
    ("naughty", messages::gm::GM_HELP_NAUGHTY),
    ("lp", messages::gm::GM_HELP_LP),
    ("addlp", messages::gm::GM_HELP_ADDLP),
    ("setlp", messages::gm::GM_HELP_SETLP),
    ("evermarks", messages::gm::GM_HELP_EVERMARKS),
    ("corpevermarks", messages::gm::GM_HELP_CORPEVERMARKS),
    ("addevermarks", messages::gm::GM_HELP_ADDEVERMARKS),
    ("setevermarks", messages::gm::GM_HELP_SETEVERMARKS),
    ("addcorpevermarks", messages::gm::GM_HELP_ADDCORPEVERMARKS),
    ("setcorpevermarks", messages::gm::GM_HELP_SETCORPEVERMARKS),
    ("secstatus", messages::gm::GM_HELP_SECSTATUS),
    ("missioncomplete", messages::gm::GM_HELP_MISSIONCOMPLETE),
    ("corpcreate", messages::gm::GM_HELP_CORPCREATE),
    ("setalliance", messages::gm::GM_HELP_SETALLIANCE),
    ("joinalliance", messages::gm::GM_HELP_JOINALLIANCE),
    ("session", messages::gm::GM_HELP_SESSION),
    ("setstanding", messages::gm::GM_HELP_SETSTANDING),
    ("where", messages::gm::GM_HELP_WHERE),
    ("version", messages::gm::GM_HELP_VERSION),
    ("who", messages::gm::GM_HELP_WHO),
    ("wallet", messages::gm::GM_HELP_WALLET),
    ("hangar", messages::gm::GM_HELP_HANGAR),
    ("maxagentstandings", messages::gm::GM_HELP_MAXAGENTSTANDINGS),
    ("fullstandings", messages::gm::GM_HELP_FULLSTANDINGS),
    ("help", messages::gm::GM_HELP_HELP),
    ("shutdown", messages::gm::GM_HELP_SHUTDOWN),
];

fn slash_error(text: String) -> CallError {
    CallError::User { msg: messages::MSG_SLASH_ERROR.into(), dict: vec![("reason".into(), Value::unicode(text))] }
}

fn help() -> String {
    let mut entries: Vec<String> = COMMANDS.iter().map(|(_, usage)| (*usage).to_owned()).collect();
    if crate::lua::enabled() { entries.extend(crate::lua::command_help().into_iter().map(|(_, help)| help)); }
    entries.join("\n")
}

fn limit_list(mut text: String, header: bool) -> String {
    let Some(end) = text.match_indices('\n').nth(LIST_ROW_LIMIT - 1 + usize::from(header)).map(|(i, _)| i) else {
        return text;
    };
    let omitted = text[end + 1..].lines().count();
    if omitted > 0 {
        text.truncate(end);
        return finish_list(text, omitted);
    }
    text
}

/// Append the shared truncation footer; `omitted` counts rows never rendered.
fn finish_list(mut text: String, omitted: usize) -> String {
    if omitted > 0 {
        text.push('\n');
        text.push_str(&messages::gm::gm_rows_truncated(omitted));
    }
    text
}


/// A type by ID or (partial) name.
async fn resolve_type(c: &Client, arg: &str) -> Result<(i32, String), CallError> {
    let row = match arg.parse::<i32>() {
        Ok(id) => c.sde.types.get(id),
        Err(_) => {
            let lower = infinity_storage::dao::slash::lower_pattern(&c.db, arg).await.map_err(db_err)?;
            let pattern = format!("%{lower}%");
            c.sde.types.iter().filter_map(|t| {
                let name = t.name.as_ref()?;
                if t.published != Some(true) { return None; }
                let folded = t.lower_name.as_ref()?;
                matches_pattern(folded, &pattern).then_some((t, *folded == lower, name.chars().count()))
            }).min_by_key(|(t, exact, len)| (!exact, *len, t.type_id)).map(|(t, _, _)| t)
        }
    };
    row.map(|t| (t.type_id, t.name.as_ref().expect("type name").clone())).ok_or_else(|| slash_error(messages::gm::gm_unknown_type(arg)))
}



fn create_quantity(arg: Option<&str>) -> Result<i64, CallError> {
    let Some(arg) = arg else { return Ok(1) };
    let quantity = (|| {
        let multiplier = match arg.as_bytes().last() {
            Some(b'k' | b'K') => Some(QUANTITY_KILO),
            Some(b'm' | b'M') => Some(QUANTITY_MEGA),
            Some(b'b' | b'B') => Some(QUANTITY_BILLION),
            Some(b't' | b'T') => Some(QUANTITY_TRILLION),
            _ => None,
        };
        let number = if multiplier.is_some() { &arg[..arg.len() - 1] } else { arg };
        let (whole, fraction) = match (multiplier, number.split_once('.')) {
            (Some(_), Some((whole, fraction))) if !fraction.is_empty() => (whole, Some(fraction)),
            (_, None) => (number, None),
            _ => return None,
        };
        if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let mut quantity = whole.parse::<i64>().ok()?.checked_mul(multiplier.unwrap_or(1))?;
        if let Some(fraction) = fraction {
            let mut place = multiplier?;
            for digit in fraction.bytes() {
                if !digit.is_ascii_digit() { return None; }
                if place > 1 {
                    place /= QUANTITY_RADIX;
                    quantity = quantity.checked_add(i64::from(digit - b'0').checked_mul(place)?)?;
                } else if digit != b'0' {
                    return None;
                }
            }
        }
        (1..=infinity_core::consts::MAX_STACK_QUANTITY).contains(&quantity).then_some(quantity)
    })();
    quantity.ok_or_else(|| slash_error(messages::gm::gm_create_quantity_invalid()))
}

async fn create(c: &mut Client, args: &[String]) -> Result<String, CallError> {
    let Some(what) = args.first() else { return Err(slash_error(messages::gm::GM_CREATE_USAGE.into())) };
    let qty = create_quantity(args.get(1).map(String::as_str))?;
    let (type_id, name) = resolve_type(c, what).await?;
    let char_id = c.session.int("charid").unwrap_or(0);
    let (location, flag) = match (c.session.int("stationid"), c.session.int("shipid")) {
        (Some(station), _) => (station, FLAG_HANGAR),
        (None, Some(ship)) => (ship, FLAG_CARGO),
        _ => return Err(slash_error(messages::gm::GM_NOWHERE_TO_PUT_ITEM.into())),
    };
    let ships: Vec<_> = c.session.int("solarsystemid").filter(|_| flag == FLAG_CARGO)
        .map(|system| (system, location)).into_iter().collect();
    let armed = super::combat::loaded::LoadedHolds::arm(&c.world, &ships, notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship_lock = if let Some(&(_, ship)) = ships.first() {
        Some(c.world.lock_ship(ship).await)
    } else { None };
    let mut holds = super::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)).await?;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let settlement = holds.settlement();
    let world = c.world.clone();
    holds.may_execute();
    let result = db.transaction(
        |tx, outbox| {
            let sde = sde.clone();
            let settlement = settlement.clone();
            Box::pin(async move {
                settlement.lock_roots_in(tx).await?;
                settlement.settle_in(tx, outbox).await?;
                if flag == FLAG_CARGO { settlement.refresh_cargo_on_commit(outbox); }
                super::items::deposit(tx, &sde, outbox, &super::inventory::destination::Destination::owned(char_id, location, flag), type_id, qty, 0, None).await.map(|_| ())
            })
        },
        |value, outbox| async move { crate::db::outbox::dispatch_client(value, outbox, c) },
    ).await;
    holds.finish(&db, &world, result, &[]).await?;
    Ok(messages::gm::gm_created_item(qty, &name, type_id))
}

fn parse_amount(args: &[String], integer_digits: usize, decimals: usize, signed: bool) -> Option<String> {
    let [arg] = args else { return None };
    let amount = arg.replace(',', "");
    let digits = if signed { amount.strip_prefix('-').or_else(|| amount.strip_prefix('+')).unwrap_or(&amount) } else { &amount };
    let (integer, fraction) = match digits.split_once('.') {
        Some((integer, fraction)) if decimals > 0 => (integer, Some(fraction)),
        Some(_) => return None,
        None => (digits, None),
    };
    if integer.is_empty() || integer.len() > integer_digits || !integer.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(fraction) = fraction {
        if fraction.is_empty() || fraction.len() > decimals || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    Some(amount)
}

fn exceeds_cap(exact: &str, cap: &str) -> bool {
    let (integer, fraction) = exact.split_once('.').unwrap_or((exact, ""));
    let integer = integer.trim_start_matches('0');
    let cap = cap.trim_start_matches('0');
    integer.len() > cap.len()
        || (integer.len() == cap.len() && (integer > cap
            || (integer == cap && fraction.bytes().any(|b| b != b'0'))))
}


async fn wallet(c: &mut Client, args: &[String], command: &str) -> Result<String, CallError> {
    let (usage, digits, decimals) = match command {
        "setisk" => (messages::gm::GM_SET_ISK_USAGE, ISK_INTEGER_DIGITS, ISK_DECIMALS),
        "addisk" => (messages::gm::GM_ADD_ISK_USAGE, ISK_INTEGER_DIGITS, ISK_DECIMALS),
        "setplex" => (messages::gm::GM_SET_PLEX_USAGE, PLEX_DIGITS, 0),
        "addplex" => (messages::gm::GM_ADD_PLEX_USAGE, PLEX_DIGITS, 0),
        _ => unreachable!(),
    };
    let amount = parse_amount(args, digits, decimals, command == "addisk").ok_or_else(|| slash_error(usage.into()))?;
    let _guard = infinity_economy::market::lock().await;
    match command {
        "setisk" | "addisk" => {
            let char_id = c.session.int("charid").unwrap_or(0);
            let world = c.world.clone();
            let set = command == "setisk";
            let amount = infinity_core::isk::IskAmount::parse_decimal(&amount).map_err(|_| slash_error(messages::gm::GM_AMOUNT_TOO_LARGE.into()))?;
            let (balance, delta) = c.db.transaction(
                |tx, outbox: &mut crate::db::outbox::Outbox| {
                    Box::pin(async move {
                    use infinity_storage::dao::wallets::{characters, WalletMutation};
                    let before = characters::balance(tx, char_id).await.map_err(db_err)?;
                    if !set && amount.is_zero() {
                        return Ok::<_, CallError>((before, infinity_core::isk::IskAmount::ZERO));
                    }
                    let magnitude = if amount.is_negative() {
                        amount.checked_neg().ok_or_else(|| slash_error(messages::gm::GM_AMOUNT_TOO_LARGE.into()))?
                    } else {
                        amount
                    };
                    let result = if set {
                        characters::set(tx, char_id, amount).await
                    } else if amount.is_negative() {
                        characters::debit(tx, char_id, magnitude).await
                    } else {
                        characters::credit(tx, char_id, amount).await
                    }.map_err(db_err)?;
                    let balance = match result {
                        WalletMutation::Applied(balance) => balance,
                        WalletMutation::Overflow => return Err(slash_error(messages::gm::GM_AMOUNT_TOO_LARGE.into())),
                        WalletMutation::Missing => return Err(db_err(anyhow::anyhow!("wallet owner missing"))),
                        WalletMutation::Insufficient(have) => return Err(infinity_economy::wallets::not_enough_money(have, magnitude)),
                    };
                    let delta = balance.checked_sub(before).ok_or_else(|| slash_error(messages::gm::GM_AMOUNT_TOO_LARGE.into()))?;
                    if !delta.is_zero() {
                        outbox.event(crate::lua::events::GameEvent::WalletChanged { owner_id: char_id, account_key: infinity_core::consts::ACCOUNT_CASH, balance, delta });
                    }
                    Ok::<_, CallError>((balance, delta))
                    })
                },
                |value, outbox| async move { crate::db::outbox::dispatch_world(value, outbox, &world) },
            ).await?;
            let projected = balance.client_isk(infinity_core::isk::personal_client_cap());
            if !delta.is_zero() { c.notify("OnAccountChange", vec![Value::str("cash"), Value::Int(char_id), Value::Float(projected)]); }
            let exact = balance.decimal();
            let shown = exceeds_cap(&exact, &format!("{CLIENT_MAX_ISK:.0}")).then_some(projected);
            Ok(messages::gm::gm_balance(&exact, shown))
        }
        "setplex" | "addplex" => {
            use infinity_economy::plex_vault; use infinity_economy::plex_vault::{VaultAudience, VaultChange, VaultContext, VaultKind};
            let value: i128 = amount.parse().map_err(|_| slash_error(messages::gm::GM_AMOUNT_TOO_LARGE.into()))?;
            let (change, kind) = if command == "setplex" { (VaultChange::Set(value), VaultKind::GmSet) } else { (VaultChange::Add(value), VaultKind::GmAdd) };
            let user = c.login.user_id;
            let actor = c.session.int("charid");
            let audience = match actor {
                Some(character_id) if c.world.is_online(character_id) => VaultAudience::Account,
                character_id => VaultAudience::UnpublishedCaller { character_id },
            };
            let db = c.db.clone();
            let entry = db.transaction(
                move |tx, outbox| Box::pin(async move {
                    plex_vault::change_in(tx, outbox, user, actor, change, VaultContext { kind, item_id: None, reference: None }, audience).await?
                        .ok_or_else(|| slash_error(messages::gm::GM_AMOUNT_TOO_LARGE.into()))
                }),
                |entry, outbox| async move { crate::db::outbox::dispatch_client(entry, outbox, c) },
            ).await?;
            let exact = entry.balance.to_string();
            let shown = (entry.balance > i128::from(CLIENT_MAX_SHORT_AMOUNT)).then_some(entry.projected);
            Ok(messages::gm::gm_plex_balance(&exact, shown))
        }
        _ => unreachable!(),
    }
}

async fn heal(c: &mut Client) -> Result<String, CallError> {
    if c.session.int("stationid").is_some_and(|station| station > 0) {
        super::repair::heal_docked(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, &c.sde).await?;
        return Ok(messages::gm::GM_HEALED_DOCKED.into());
    }
    let expected = infinity_core::session::OnlineSession::from_session(&c.session)
        .ok_or_else(|| slash_error(messages::gm::GM_DOGMA_NO_SHIP.into()))?;
    match super::repair::heal_space(&expected, &c.db, &c.world, &c.sde).await? {
        super::repair::SpaceHealOutcome::Complete => Ok(messages::gm::GM_HEALED_SPACE.into()),
        super::repair::SpaceHealOutcome::ModulesOnly => Ok(messages::gm::GM_HEAL_MODULES_ONLY.into()),
    }
}

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "slash" || call.method != "SlashCmd" {
        return None;
    }

    let bare = call.args.first().and_then(|v| v.as_text())
        .is_none_or(|line| line.trim().trim_start_matches('/').trim().is_empty());
    let result = execute(c, call).await?;
    if !bare {
        feedback::publish(c, &result);
    }
    Some(result)
}

async fn execute(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let line = call.args.first().and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default();
    let line = line.trim().trim_start_matches('/');
    let words = match args::tokenize(line) {
        Ok(words) => words,
        Err(error) => return Some(Err(error)),
    };
    let command = words.first().map(|s| s.to_lowercase()).unwrap_or_default();
    let args = words.get(1..).unwrap_or_default();
    if command == "dailygoals" {
        return Some(daily_goals::command(c, args).await.map(Value::unicode));
    }
    if crate::lua::enabled() {
        if let Some(result) = crate::lua::command(c, &command, args).await {
            return Some(result.map(Value::unicode));
        }
    }
    if c.login.role & GM_ROLES == 0 {
        return Some(Err(slash_error(messages::gm::GM_ROLE_REQUIRED.into())));
    }
    if command.is_empty() {
        let mut names: Vec<String> = COMMANDS.iter().map(|(n, _)| messages::gm::gm_command_name(n)).collect();
        if crate::lua::enabled() { names.extend(crate::lua::command_help().into_iter().map(|(name, _)| messages::gm::gm_command_name(&name))); }
        return Some(Err(slash_error(messages::gm::gm_command_list(&names.join(", ")))));
    }
    info!(target: "infinity_server::services::slash", user = c.login.user_id, "slash: /{line}");
    let result = match command.as_str() {
        "grantrename" => character_profile::grant_rename(c, args).await,
        "grantrecustomize" => character_profile::grant_recustomize(c, args).await,
        "announce" => announce::command(c, args),
        "tr" => transport::command(c, args).await,
        "dock" => transport::dock(c, args).await,
        "solar" => transport::solar(c, args).await,
        "tele" => transport::tele(c, args).await,
        "wh" | "wormhole" => wormholes::command(c, &command, args).await,
        "scanall" | "sigscan" => super::exploration::gm_scan_all(c).await,
        "sites" | "sigs" => super::exploration::gm_sites(c).await,
        "overlayrefresh" => if args.is_empty() { super::exploration::gm_overlay_refresh(c) } else { Err(slash_error(messages::gm::GM_OVERLAY_REFRESH_USAGE.into())) },
        "create" | "createitem" => create(c, args).await,
        "setisk" | "addisk" | "setplex" | "addplex" => wallet(c, args, &command).await,
        "clonegrade" => subscriptions::run(c, args).await,
        "heal" => heal(c).await,
        "dogma" => dogma::command(c, args).await,
        "jobs" => jobs::command(&c.db, args).await,
        "effects" => effects::command(args),
        "effect" => effects::visual_command(c, args).await,
        "hitchance" => hitchance::command(c, args).await,
        "expertsystem" => expert_systems::command(c, args).await,
        "giveskill" | "allskills" | "removeskill" | "givestarterskills" | "backintime" | "setattr" => skills::command(c, &command, args).await,
        "allskins" => all_skins::command(c, args).await,
        // eve/devtools/script/dna.py:118-124 creates and returns the item ID without boarding; the caller must board separately.
        "spawn" => return Some(items::spawn(c, args).await.map(Value::Int)),
        "ship" | "fit" | "unload" | "unfit" | "load" | "online" | "iteminfo" | "typeinfo" | "jetcan" => items::command(c, &command, args).await,
        "entity" | "npc" | "npcclear" | "wreck" | "container" => npc::command(c, &command, args).await,
        "sysjunkclear" | "testclear" => debris::command(c, &command, args).await,
        "loadsys" | "loadallsys" | "unloadallsys" => world::command(c, &command, args).await,
        "suicide" => death::command(c, args).await,
        "dmg" => combat::command(c, &command, args).await,
        "invu" => npc_control::command(c, args).await,
        "cwatch" | "naughty" => crimewatch::command(c, &command, args).await,
        "dirt" => appearance::command(c, args).await,
        "killmark" | "killmarks" => appearance::killmarks(c, args).await,
        "lp" | "addlp" | "setlp" | "evermarks" | "corpevermarks" | "addevermarks" | "setevermarks" | "addcorpevermarks" | "setcorpevermarks" | "missioncomplete" | "corpcreate" | "setalliance" | "joinalliance" => social::command(c, &command, args).await,
        "secstatus" | "session" | "where" | "who" | "wallet" | "hangar" | "version" => info::command(c, &command, args).await,
        "setstanding" | "maxagentstandings" | "fullstandings" => social::command(c, &command, args).await,
        "help" => Ok(help()),
        "shutdown" => shutdown::command(c, args),
        other => Err(slash_error(messages::gm::gm_unknown_command(other, &help()))),
    };
    let listing = matches!(command.as_str(), "sites" | "sigs" | "session" | "lp" | "iteminfo" | "typeinfo")
        || (matches!(command.as_str(), "wh" | "wormhole") && args.first().is_some_and(|s| s.eq_ignore_ascii_case("status")))
        || (command == "dogma" && args.get(1).is_some_and(|s| s == "list"));
    let header = matches!(command.as_str(), "session" | "lp" | "typeinfo");
    Some(result.map(|text| Value::unicode(if listing { limit_list(text, header) } else { text })))
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-content", feature = "tests-effects", feature = "tests-inventory", feature = "tests-ships", feature = "tests-slash", feature = "tests-social")))]
pub(in crate::services) mod tests;
