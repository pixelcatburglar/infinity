//! Closed executor voting and bound alliance metadata/relationship mutations.
//! Callers retain transaction, policy pin and live law publication ownership.
use super::*;
use infinity_service::corporation::{self as permissions, is_player_corp};
use infinity_core::time::filetime_now;
pub async fn support_executor(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, me: i64, corp: i64, alliance: i64, candidate: i64, rules: &policy::Policy) -> Result<(), CallError> {
            if !infinity_storage::dao::corporations::registry::lock_admission(ex, &[alliance], &[corp, candidate], &[me]).await.map_err(db_err)?
                || !permissions::is_active_ceo(ex, me, corp).await? { return Err(notify_error(messages::CORP_CEO_REQUIRED_TO_CHOOSE_EXECUTOR)); }
            let members = member_lines(ex, alliance).await?;
            if !members.iter().any(|(id, _)| *id == candidate) || !members.iter().any(|(id, _)| *id == corp) {
                return Err(notify_error(messages::CORP_NOT_ALLIANCE_MEMBER));
            }
            if !dao::exists(ex, alliance).await.map_err(db_err)? { return Err(notify_error(messages::ALLIANCE_NOT_FOUND)); }
            let current = dao::alliance(ex, alliance).await.map_err(db_err)?
                .filter(|row| !row.deleted).ok_or_else(|| notify_error(messages::CORP_NOT_ALLIANCE_MEMBER))?;
            if current.dictatorial && current.executor != Some(candidate) {
                return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
            }
            let old = members.iter().find(|(id, _)| *id == corp).map(|(_, line)| line.clone());
            dao::support(ex, corp, candidate).await.map_err(db_err)?;
            queue_member_changed(ex, outbox, alliance, corp, old).await?;
            let votes = dao::votes(ex, alliance, candidate).await.map_err(db_err)?;
            if rules.voting.elects(votes.backing, votes.total) {
                let old_alliance = alliance_line_of(ex, alliance).await?;
                if dao::elect_executor(ex, alliance, candidate).await.map_err(db_err)? > 0 {
                    queue_alliance_changed(ex, outbox, alliance, old_alliance).await?;
                }
            }
            Ok(())
}

pub async fn update(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, me: i64, corp: i64, alliance: i64, description: &str, url: &str) -> CallResult {
                        if !infinity_storage::dao::corporations::registry::lock_admission(ex, &[alliance], &[corp], &[me]).await.map_err(db_err)?
                            || membership(ex, me).await?.0 != corp || !executor_director(ex, me, alliance).await? {
                            return Err(notify_error(messages::EXECUTOR_CORP_DIRECTOR_REQUIRED_TO_EDIT_ALLIANCE));
                        }
                        let old = alliance_line_of(ex, alliance).await?;
                        dao::update_alliance(ex, alliance, &description, &url).await.map_err(db_err)?;
                        queue_alliance_changed(ex, outbox, alliance, old).await?;
                        Ok(Value::None)
}

pub async fn relationship(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, me: i64, corp: i64, alliance: i64, to: i64, relationship: Option<i32>) -> CallResult {
                    if !infinity_storage::dao::corporations::registry::lock_admission(ex, &[alliance], &[corp], &[me]).await.map_err(db_err)?
                        || membership(ex, me).await?.0 != corp || !executor_director(ex, me, alliance).await? {
                        return Err(notify_error(messages::EXECUTOR_CORP_DIRECTOR_REQUIRED_TO_SET_RELATIONSHIP));
                    }
                    let old = dao::relationship(ex, alliance, to).await.map_err(db_err)?;
                    match relationship {
                        Some(rel) => { dao::set_relationship(ex, alliance, to, rel).await.map_err(db_err)?; }
                        None => { dao::delete_relationship(ex, alliance, to).await.map_err(db_err)?; }
                    }
                    let line = |rel: Option<i32>| rel.map(|r| vec![Value::Int(to), Value::Int(r as i64)]);
                    let ch = change(RELATIONSHIP_COLUMNS, line(old).as_deref(), line(relationship).as_deref());
                    queue_tell(ex, outbox, alliance, None, "OnAllianceRelationshipChanged", vec![Value::Int(alliance), Value::Int(to), ch]).await?;
                    Ok(Value::None)
}

pub async fn delete_member<O: AllianceEffects>(ex: &(impl Executor + ?Sized), outbox: &mut O, actor: Option<(i64, i64)>, alliance: i64, corp: i64, now: i64, admitted: &O::Admitted, rules: &policy::Policy, economic: bool, stale_error: impl FnOnce() -> CallError + Send, mark_written: impl FnOnce() + Send) -> CallResult {
                if let Some((me, my_corp)) = actor {
                    if !infinity_storage::dao::corporations::registry::lock_admission(ex, &[alliance], &[my_corp, corp], &[me]).await.map_err(db_err)?
                        || membership(ex, me).await?.0 != my_corp { return Err(notify_error(messages::NOT_AUTHORIZED_TO_REMOVE_CORP_FROM_ALLIANCE)); }
                    let allowed = if corp == my_corp { permissions::is_active_ceo(ex, me, corp).await? } else { executor_director(ex, me, alliance).await? };
                    if !allowed { return Err(notify_error(messages::NOT_AUTHORIZED_TO_REMOVE_CORP_FROM_ALLIANCE)); }
                } else if !infinity_storage::dao::corporations::registry::lock_admission(ex, &[alliance], &[corp], &[]).await.map_err(db_err)?
                    || !infinity_storage::dao::bills::alliance::closing(ex, alliance).await.map_err(db_err)? {
                    return Err(notify_error(messages::NOT_AUTHORIZED_TO_REMOVE_CORP_FROM_ALLIANCE));
                }
                let members = member_lines(ex, alliance).await?;
                if !members.iter().any(|(id, _)| *id == corp) { return Err(notify_error(messages::CORP_NOT_ALLIANCE_MEMBER)); }
                if members.len() == 1 && !economic { return Err(stale_error()); }
                mark_written();
                leave_alliance(ex, outbox, corp, now, admitted, rules).await?;
                Ok(Value::None)
}

/// Public alliance registry reads, including age filtering and exact wire shapes.
pub async fn public(ex: &(impl Executor + ?Sized), call: &Call<'_>) -> Option<CallResult> {
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int()).unwrap_or(0);
    // ---- public ----
    match call.method {
        "GetDaysInAlliance" | "GetAllianceMembersOlderThan" => {
            let [Value::Int(alliance), Value::Int(argument)] = call.args else {
                return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)));
            };
            if call.bound || *alliance <= 0 || *argument < 0 || !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()) {
                return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)));
            }
            return Some(async {
                let now = filetime_now();
                let members = dao::members(ex, *alliance).await.map_err(db_err)?;
                let days = |joined| now.saturating_sub(joined).max(0) / infinity_core::consts::FILETIME_DAY;
                if call.method == "GetDaysInAlliance" {
                    Ok(Value::Int(members.iter().find(|member| member.corporation == *argument).map(|member| days(member.joined)).unwrap_or(0)))
                } else {
                    Ok(Value::list(members.into_iter().filter(|member| days(member.joined) >= *argument).map(|member| Value::Int(member.corporation))))
                }
            }.await);
        }
        "GetAlliance" if !call.bound => return Some(alliance_row(ex, int(0)).await),
        "GetAlliancePublicInfo" => return Some(alliance_row(ex, int(0)).await),
        // GetRankedAlliances(maxLen): the largest alliances by pilots.
        "GetRankedAlliances" => {
            let limit = call.args.first().and_then(|v| v.as_int()).unwrap_or(DEFAULT_RANKED_LIMIT).clamp(1, MAX_RANKED_LIMIT);
            return Some(match dao::ranked(ex, limit).await {
                Ok(rows) => {
                    let header = alliance_header();
                    Ok(crowset(&header, rows.into_iter().map(|r| header.row(&alliance_line(r))).collect()))
                }
                Err(e) => Err(db_err(e)),
            });
        }
        // [row(corporationID, ...)] of an alliance's members (info window).
        "GetAllianceMembers" => {
            return Some(member_lines(ex, int(0)).await.map(|lines| {
                let header = member_header();
                crowset(&header, lines.into_iter().map(|(_, l)| header.row(&l)).collect())
            }))
        }
        // GetEmploymentRecord(corporationID): its alliances, newest first, then its founding
        // (the info window leaves the last entry out).
        "GetEmploymentRecord" => {
            let corp = int(0);
            if !is_player_corp(corp) {
                return Some(Ok(Value::list([])));
            }
            let rows = dao::employment(ex, corp).await;
            return Some(match rows {
                Ok(rows) => {
                    let header = DbRowDescriptor::new([("allianceID", DbType::I4), ("startDate", DbType::FileTime), ("deleted", DbType::Bool)]);
                    Ok(crowset(
                        &header,
                        rows.iter()
                            .map(|r| header.row(&[r.alliance.map(Value::Int).unwrap_or(Value::None), Value::Int(r.start), Value::Bool(r.deleted)]))
                            .collect(),
                    ))
                }
                Err(e) => Err(db_err(e)),
            });
        }
        _ => {}
    }
    None
}

/// Bound reads use the same shared bill authority as the other ledger consumers.
pub async fn read(ex: &(impl Executor + ?Sized), me: i64, alliance: i64, call: &Call<'_>) -> Option<CallResult> {
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int()).unwrap_or(0);
    Some(match call.method {
        "GetAlliance" => alliance_row(ex, alliance).await,
        "GetMembers" => member_lines(ex, alliance).await.map(|lines| {
            let header = member_header();
            indexed_rowset(&header, "corporationID", lines.into_iter().map(|(corp, l)| (corp, header.row(&l))).collect())
        }),
        "GetRelationships" => match dao::relationships(ex, alliance).await {
            Ok(rows) => {
                let header = relationship_header();
                let rows = rows.iter().map(|r| (r.to, header.row(&[Value::Int(r.to), Value::Int(r.value as i64)]))).collect();
                Ok(indexed_rowset(&header, "toID", rows))
            }
            Err(e) => Err(db_err(e)),
        },
        "GetBills" => infinity_economy::bills::bills(ex, me, alliance, false).await,
        "GetBillsReceivable" => infinity_economy::bills::bills(ex, me, alliance, true).await,
        "GetBillBalance" => {
            if let Err(error) = infinity_economy::bills::authorize_read(ex, me, alliance).await {
                return Some(Err(error));
            }
            match infinity_storage::dao::bills::get(ex, int(0)).await {
                Ok(Some(bill)) if bill.debtor_id == alliance && bill.status == infinity_core::consts::BILL_STATUS_UNPAID => Ok(Value::Float(bill.amount.wire_isk())),
                Ok(_) => Ok(Value::Float(0.0)),
                Err(e) => Err(db_err(e)),
            }
        },
        _ => return None,
    })
}
