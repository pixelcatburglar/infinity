//! Closed corporation registry RPC decoding and response construction.
//! Uses game corporation rows and canonical membership authority. The caller supplies live
//! tracking observations and dispatches the real transaction outbox after commit.
use super::*;
use std::future::Future;
use infinity_core::consts::TYPE_CHARACTER;
use infinity_service::{values::rowset, call::value_id_list};
use infinity_service::corporation::{self as permissions, membership, is_player_corp};
use crate::corps::roles::{self, delete_title, execute_actions, info_window_data, potential_ceos, title_rowset, titles, update_member, update_titles};
use crate::corps::{ceo_of, members, profile, shares};
use infinity_core::messages;
use infinity_core::time::filetime_now;

/// Client tracking UI marks an online member with a negative elapsed-hour value.
const TRACKING_ONLINE_HOURS: i64 = -1;

pub async fn dispatch<C, O, D, R, P, T, TFut, A, AFut>(db: &C, sde: &Arc<Sde>, me: i64, corp: i64, governance_bound: i64, call: &Call<'_>, presence: P, dispatch: D, dispatch_roles: R, transfer: T, payout: A) -> Option<CallResult>
where C: TransactionContext<O> + TransactionContext<()>, O: Default + runtime::GovernanceEffects + infinity_economy::wallets::WalletEvents,
    D: Fn(Value, O) -> CallResult + Send + Sync, R: Fn((), O) -> Result<(), CallError> + Send + Sync, P: Fn(i64) -> Option<Option<i64>> + Sync,
    T: Fn(i64, i64, i64, bool) -> TFut + Sync, TFut: Future<Output = Result<(), CallError>> + Send,
    A: Fn(bool, f64) -> AFut + Sync, AFut: Future<Output = Result<(), CallError>> + Send {
    if let Some(request) = super::org_social::decode(call) {
        return Some(match request {
            Ok(request) => crate::orgs::execute(db, me, crate::orgs::Owner::Corporation(governance_bound), request, &dispatch).await,
            Err(error) => Err(error),
        });
    }
    let int = |i: usize| call.args.get(i).and_then(Value::as_int);
    if matches!(call.method, "GetEveOwners" | "GetNumberOfPotentialCEOs") {
        match permissions::load(db, me).await {
            Ok(Some(authority)) if authority.corporation == governance_bound && (authority.live || !is_player_corp(governance_bound)) => {}
            Ok(_) => return Some(Err(notify_error(messages::CANNOT_MODIFY_MEMBER_ROLES))),
            Err(error) => return Some(Err(error)),
        }
    }
    Some(match call.method {
        "GetAggressionSettings" => crate::corps::aggression::read(db, sde, governance_bound).await,
        // base_corporation and corp_ui_home: live read and director-only saved boolean.
        "DoesCorpRestrictCorpMails" => super::mail_settings::setting(db, me, governance_bound, None).await,
        "RegisterNewCorpMailRestrictionSettings" => match call.args {
            [Value::Bool(restricted)] => super::mail_settings::setting(db, me, governance_bound, Some(*restricted)).await,
            _ => Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)),
        },
        "DeclareWarAgainst" => Err(notify_error(messages::wars::AGGRESSIVE_UNAVAILABLE)),
        "CharGetAllyBaseCost" => Ok(Value::Int(0)),
        "SetStructureReinforceDefault" | "RegisterNewAcceptStructureSettings" => Err(notify_error(messages::structures::UNAVAILABLE)),
        "GetPendingAutoKicks" => db.transaction(
            |tx, _: &mut ()| Box::pin(async move {
                if !is_player_corp(governance_bound)
                    || !registry::lock_admission(tx, &[], &[governance_bound], &[me]).await.map_err(db_err)?
                    || !permissions::has(tx, me, governance_bound, ROLE_DIRECTOR).await? {
                    return Err(notify_error(messages::CANNOT_MODIFY_MEMBER_ROLES));
                }
                let rows = infinity_storage::dao::corporations::pending_kicks::list(tx, governance_bound).await.map_err(db_err)?;
                Ok(Value::list(rows.into_iter().map(|row| Value::tuple([Value::Int(row.character_id), Value::Int(row.issuer_id)]))))
            }),
            |value, ()| std::future::ready(Ok(value)),
        ).await,
        // GetSuggestedTickerNames(name) -> [KeyVal(tickerName)]
        "GetSuggestedTickerNames" => {
            let name = call.args.first().and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default();
            Ok(Value::list(crate::alliances::suggested_names(&name).into_iter().map(|t| keyval([("tickerName", Value::str(t))]))))
        }
        // InsertApplication(corporationID, text)
        "InsertApplication" => insert_application(db, me, int(0).unwrap_or(0), call.args.get(1).and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default(), &dispatch).await,
        // InsertInvitation(characterID)
        "InsertInvitation" => insert_invitation(db, me, int(0).unwrap_or(0), &dispatch).await,
        "GetMyApplications" => applications(db, registry::ApplicationFilter::Character, me, true).await,
        "GetApplications" | "GetOldApplications" => corporation_applications(db, me, governance_bound, call.method == "GetOldApplications").await,
        "GetMyOldApplications" => old_applications(db, me).await,
        // [row(ownerID, ownerName, typeID, gender)] of the members.
        "GetEveOwners" => match dispatch_dao::owners(db, corp).await
        {
            Ok(rows) => {
                let header = DbRowDescriptor::new([("ownerID", DbType::I4), ("ownerName", DbType::WStr), ("typeID", DbType::I2), ("gender", DbType::I2)]);
                Ok(Value::list(rows.iter().map(|r| {
                    header.row(&[Value::Int(r.character_id), Value::unicode(r.name.as_str()), Value::Int(TYPE_CHARACTER as i64), Value::Int(r.gender_id)])
                })))
            }
            Err(e) => Err(db_err(e)),
        },
        // The client requests one-based pages and caches the result-set object.
        "GetMembersPaged" => {
            const PER_PAGE: i64 = 50;
            let Some(page) = int(0).filter(|page| *page > 0 && *page <= i64::MAX / PER_PAGE) else {
                return Some(Err(notify_error(messages::CANNOT_MODIFY_MEMBER_ROLES)));
            };
            members::page(db, me, governance_bound, page, PER_PAGE).await.map(|(rows, total)| {
                Value::instance("eve.common.script.util.pagedCollection.PagedResultSet", [
                    ("collection", Value::list(rows.iter().map(|row| member_row(row, governance_bound)))),
                    ("totalCount", Value::Int(total)), ("page", Value::Int(page)), ("perPage", Value::Int(PER_PAGE)),
                ])
            })
        }
        "GetMember" => {
            let id = int(0).unwrap_or(0);
            members::rows(db, me, governance_bound, registry::MemberFilter::Include, &[id], false).await.map(|rows| rows.first().map(|r| member_row(r, governance_bound)).unwrap_or(Value::None))
        }
        "GetMembersByIds" => {
            let ids = value_id_list(call.args.first());
            members::rows(db, me, governance_bound, registry::MemberFilter::Include, &ids, false).await.map(|rows| Value::list(rows.iter().map(|r| member_row(r, governance_bound))))
        }
        "GetMemberIDsByQuery" => members::query(db, sde, me, governance_bound, call).await,
        "GetMemberTrackingInfo" | "GetMemberTrackingInfoSimple" => members::rows(db, me, governance_bound, registry::MemberFilter::All, &[], call.method == "GetMemberTrackingInfo").await.map(|rows| {
            let detailed = call.method == "GetMemberTrackingInfo";
            let mut header = vec!["characterID", "lastOnline", "title", "baseID", "startDateTime",
                "roles", "rolesAtHQ", "rolesAtBase", "rolesAtOther", "grantableRoles", "grantableRolesAtHQ", "grantableRolesAtBase", "grantableRolesAtOther", "titleMask"];
            if detailed { header.extend(["shipTypeID", "locationID", "factionID", "logonDateTime", "logoffDateTime"]); }
            let now = filetime_now();
            rowset(&header, rows.iter().map(|r| {
                let online = presence(r.character_id);
                let last_online = if online.is_some() { Value::Int(TRACKING_ONLINE_HOURS) }
                    else { r.logoff_date.map(|stamp| Value::Float(now.saturating_sub(stamp).max(0) as f64 / infinity_core::consts::FILETIME_HOUR as f64)).unwrap_or(Value::None) };
                let mut line = vec![Value::Int(r.character_id), last_online, Value::unicode(&r.title), r.base.map(Value::Int).unwrap_or(Value::None), Value::Int(r.start_date),
                    Value::Int(r.roles), Value::Int(r.roles_hq), Value::Int(r.roles_base), Value::Int(r.roles_other),
                    Value::Int(r.grantable_roles), Value::Int(r.grantable_hq), Value::Int(r.grantable_base), Value::Int(r.grantable_other), Value::Int(r.title_mask)];
                if detailed {
                    line.extend([r.ship_type_id.map(|value| Value::Int(i64::from(value))).unwrap_or(Value::None),
                        r.station_id.or(r.solar_system_id).map(Value::Int).unwrap_or(Value::None),
                        online.flatten().map(Value::Int).unwrap_or(Value::None),
                        r.logon_date.map(Value::Int).unwrap_or(Value::None), r.logoff_date.map(Value::Int).unwrap_or(Value::None)]);
                }
                line
            }).collect())
        }),
        // [characterID] of the members who could take over as CEO (Corporation Management).
        "GetNumberOfPotentialCEOs" => match ceo_of(db, governance_bound).await {
            Ok(Some(ceo)) => potential_ceos(db, sde, governance_bound, ceo).await.map(|ids| Value::list(ids.into_iter().map(Value::Int))),
            Ok(None) => Ok(Value::list([])),
            Err(error) => Err(error),
        },
        "UpdateMember" => update_member(db, sde, me, governance_bound, call.args, &dispatch_roles).await.map(|_| Value::None),
        "UpdateMembers" => match roles::member_rowset(call.args.first()) {
            Ok(lines) => roles::update_members(db, sde, me, governance_bound, lines, Vec::new(), &dispatch_roles).await.map(|_| Value::None),
            Err(error) => Err(error),
        },
        "ExecuteActions" => execute_actions(db, sde, me, governance_bound, call, &dispatch_roles).await.map(|_| Value::None),
        "GetTitles" => match permissions::load(db, me).await {
            Ok(Some(authority)) if authority.corporation == governance_bound && (authority.live || !is_player_corp(governance_bound)) => titles(db, governance_bound).await,
            Ok(_) => Err(notify_error(messages::CANNOT_MODIFY_MEMBER_ROLES)),
            Err(error) => Err(error),
        },
        // UpdateTitle(titleID, titleName, roles, grantableRoles, rolesAtHQ, grantableRolesAtHQ, rolesAtBase, ...)
        "UpdateTitle" => update_titles(db, sde, me, governance_bound, vec![call.args.to_vec()], &dispatch_roles).await.map(|_| Value::None),
        "UpdateTitles" => match title_rowset(call.args.first()) {
            Ok(lines) => update_titles(db, sde, me, governance_bound, lines, &dispatch_roles).await.map(|_| Value::None),
            Err(error) => Err(error),
        },
        "DeleteTitle" => delete_title(db, sde, me, governance_bound, int(0).unwrap_or(0), &dispatch_roles).await.map(|_| Value::None),
        "UpdateDivisionNames" => profile::update(db, call, governance_bound, me, &dispatch).await,
        "UpdateCorporationAbilities" => update_abilities(db, sde, corp, me).await,
        // KeyVal(corpID, allianceID, title, title1..title16): a member's titles, for show info.
        "GetInfoWindowDataForChar" => info_window_data(db, int(0).unwrap_or(me)).await,
        "GetSharesByShareholder" => {
            let company = match call.args.first() {
                None | Some(Value::Int(0)) => false,
                Some(Value::Int(1)) => true,
                _ => return Some(Err(notify_error(messages::corporations::SHARE_AUTHORITY_REQUIRED))),
            };
            shares::holdings(db, me, governance_bound, company).await
        }
        "GetShareholders" => match call.args.first() {
            Some(Value::Int(issuer)) if *issuer > 0 => shares::shareholders(db, me, governance_bound, *issuer).await,
            _ => Err(notify_error(messages::corporations::SHARES_UNAVAILABLE)),
        },
        "GetMemberIDsWithMoreThanAvgShares" => match membership(db, me).await {
            Ok((actual, _)) if actual == governance_bound => infinity_storage::dao::corporations::shares::above_average_members(db, actual).await.map(|ids| Value::list(ids.into_iter().map(Value::Int))).map_err(db_err),
            Ok(_) => Err(notify_error(messages::corporations::SHARE_AUTHORITY_REQUIRED)),
            Err(e) => Err(e),
        },
        "MoveCompanyShares" | "MovePrivateShares" => {
            if call.args.len() != 3 { return Some(Err(notify_error(messages::corporations::INVALID_SHARE_TRANSFER))); }
            let (issuer, to, quantity) = match (call.args.first(), call.args.get(1), call.args.get(2)) {
                (Some(Value::Int(issuer)), Some(Value::Int(to)), Some(Value::Int(quantity))) if *issuer > 0 && *to > 0 && *quantity > 0 => (*issuer, *to, *quantity),
                _ => return Some(Err(notify_error(messages::corporations::INVALID_SHARE_TRANSFER))),
            };
            transfer(issuer, to, quantity, call.method == "MoveCompanyShares").await.map(|_| Value::None)
        }
        "PayoutDividend" => {
            if call.args.len() != 2 { return Some(Err(notify_error(messages::corporations::INVALID_DIVIDEND))); }
            let pay_shareholders = match call.args.first() {
                Some(Value::Bool(true) | Value::Int(1)) => true,
                Some(Value::Bool(false) | Value::Int(0)) => false,
                _ => return Some(Err(notify_error(messages::corporations::INVALID_DIVIDEND))),
            };
            let amount = match call.args.get(1) {
                Some(Value::Float(value)) => *value,
                _ => return Some(Err(notify_error(messages::corporations::INVALID_DIVIDEND))),
            };
            payout(pay_shareholders, amount).await.map(|_| Value::None)
        }
        "UpdateCorporation" | "UpdateLogo" => profile::update(db, call, governance_bound, me, &dispatch).await,
        "GetCorpWelcomeMail" => match dispatch_dao::welcome_mail(db, corp).await {
            Ok(r) => Ok(Value::unicode(r.unwrap_or_default())),
            Err(e) => Err(db_err(e)),
        },
        "SetCorpWelcomeMail" => welcome_mail::set(db, call, corp, me, &dispatch).await,
        _ => return None,
    })
}
