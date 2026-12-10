//! Achievement transitions, exact counters, milestone grants and score rollups.
//! Mirrors achievement state and notice models; game.achievement_* rows are
//! changed only inside the caller's transaction and shared durable receipt.
//! Category points aggregate ancestors, but the character total counts each
//! achievement milestone once. Reset preserves all delivered reward facts.
use std::collections::BTreeMap;
use infinity_content::achievements::{Achievement, ProgressMode, Reward, RewardPayload};
use infinity_sde::Sde;
use infinity_storage::dao::achievements as dao;
use crate::{db::{Transaction, outbox::Outbox}, gateway::achievements::wire};
use super::{AdminProgress, Checklist, Error, Progress, Uuid};

pub(crate) fn active(definition: &Achievement, at: i64) -> bool {
    !definition.archived
        && definition.release_unix_ms.is_none_or(|time| at >= infinity_core::time::filetime_from_unix_ms(time))
        && definition.expiration_unix_ms.is_none_or(|time| at <= infinity_core::time::filetime_from_unix_ms(time))
}
fn ancestors(sde: &Sde, mut category: Uuid) -> Result<Vec<Uuid>, Error> {
    let mut result=Vec::new();
    loop {
        result.push(category);
        let definition=sde.achievements.category(&category).ok_or(Error::NotFound)?;
        match definition.parent { Some(parent)=>category=parent,None=>return Ok(result) }
    }
}
fn payload(value: &RewardPayload) -> dao::RewardPayload {
    match *value { RewardPayload::Isk(value)=>dao::RewardPayload::Isk(value),RewardPayload::Sp(value)=>dao::RewardPayload::Sp(value),RewardPayload::Item { type_id,quantity }=>dao::RewardPayload::Item { type_id,quantity },RewardPayload::Title(id)=>dao::RewardPayload::Title(id) }
}
async fn earn(tx: &Transaction<'_>, sde: &Sde, character: i64, kind: i16, source: &Uuid, milestone: &Uuid, rewards: &[Reward], at: i64) -> Result<(), Error> {
    let metadata=sde.achievements.checkpoint_metadata();
    let version=format!("{}.{}.{}:{:08x}",metadata.version.0,metadata.version.1,metadata.version.2,metadata.crc);
    let plan=sde.achievement_policy.settlement(source,milestone).ok_or_else(||Error::Internal(anyhow::anyhow!("missing achievement settlement plan")))?;
    for id in &plan.reward_ids {
        let reward=rewards.iter().find(|reward|&reward.id==id).ok_or_else(||Error::Internal(anyhow::anyhow!("invalid achievement settlement reward")))?;
        dao::earn(tx,character,kind,source,milestone,&reward.id,&payload(&reward.payload),at,&version).await?;
    }
    Ok(())
}
async fn category_milestones(tx: &Transaction<'_>, outbox: &mut Outbox, sde: &Sde, character: i64, category: &Uuid, score: u32, at: i64) -> Result<(), Error> {
    let definition=sde.achievements.category(category).ok_or(Error::NotFound)?;
    for milestone in &definition.milestones {
        if score >= milestone.target && dao::reach(tx,character,1,category,&milestone.id,at,0).await? {
            earn(tx,sde,character,1,category,&milestone.id,&milestone.rewards,at).await?;
            outbox.notify_gateway(wire::category_milestone_notice(character,category,&milestone.id)?);
        }
    }
    Ok(())
}
fn full_members(members: Vec<dao::Member>) -> Checklist {
    let mut result=Checklist::new();
    for member in members { result.entry(member.value_type).or_default().insert(member.value); }
    result
}
fn allowed_member(definition: &Achievement, value_type: &str, value: &str) -> bool {
    match definition.mode {
        ProgressMode::Checklist { target_parameter } => definition.parameters.iter().filter(|parameter| parameter.key==target_parameter)
            .flat_map(|parameter|&parameter.matchers).any(|matcher|matcher.value_type==value_type && matcher.values.iter().any(|allowed| {
                if value_type=="achievement" {
                    use infinity_content::uuid_text::{parse, Case};
                    parse(allowed,Case::Either).is_some_and(|allowed|Some(allowed)==parse(value,Case::Either))
                } else { *allowed==value }
            })),
        ProgressMode::Set { target_value_type }=>value_type==target_value_type,
        ProgressMode::Cumulative=>false,
    }
}
/// Apply a typed delta under the caller's character lock. Returns whether the
/// final milestone was newly reached, for domain-local successor contributions.
async fn apply_delta(tx: &Transaction<'_>, outbox: &mut Outbox, sde: &Sde, character: i64, achievement: Uuid, delta: AdminProgress, at: i64, natural: bool) -> Result<bool, Error> {
    let definition=sde.achievements.achievement(&achievement).ok_or(Error::NotFound)?;
    dao::ensure_state(tx,character,&achievement).await?;
    let old=dao::state(tx,character,&achievement).await?.ok_or(Error::Conflict)?;
    if natural && (!active(definition,at) || at<=old.cutoff) { return Ok(false); }
    if old.completed_at.is_some() { return Ok(false); }
    let target=definition.milestones.last().ok_or(Error::Conflict)?.target;
    let mut sequence=old.qa_sequence;
    let (value,progress,changed)=match (&definition.mode,delta) {
        (ProgressMode::Cumulative,AdminProgress::Cumulative(delta))=>{
            // Limit the delta before addition, so even u64::MAX stays exact.
            let value=old.value+delta.min(target.saturating_sub(old.value));
            (value,Progress::Cumulative(value),value!=old.value)
        }
        (ProgressMode::Checklist { .. } | ProgressMode::Set { .. },AdminProgress::Checklist(values))=>{
            let before=dao::members(tx,character,&achievement).await?;
            let mut count=before.len() as u64;
            let mut changed=false;
            for (value_type,values) in values {
                for value in values {
                    let value=if value_type=="achievement" {
                        use infinity_content::uuid_text::{parse, format, Case};
                        format(&parse(&value,Case::Either).ok_or(Error::BadRequest)?)
                    } else { value };
                    if !allowed_member(definition,&value_type,&value) { return Err(Error::BadRequest); }
                    if count>=target { continue; }
                    if dao::add_member(tx,character,&achievement,&dao::Member { value_type:value_type.clone(),value },!natural).await? { count+=1;changed=true; }
                }
            }
            let members=if changed { dao::members(tx,character,&achievement).await? } else { before };
            (count,Progress::Checklist(full_members(members)),changed)
        }
        (ProgressMode::Set { target_value_type },AdminProgress::Set(count)) if !natural=>{
            let before=dao::members(tx,character,&achievement).await?;
            let current=before.len() as u64;
            let count=count.min(target.saturating_sub(current));
            for _ in 0..count {
                sequence=sequence.checked_add(1).ok_or(Error::Conflict)?;
                let member=dao::Member { value_type:(*target_value_type).to_owned(),value:format!("qa:{sequence}") };
                dao::add_member(tx,character,&achievement,&member,true).await?;
            }
            let members=if count>0 { dao::members(tx,character,&achievement).await? } else { before };
            (current+count,Progress::Checklist(full_members(members)),count>0)
        }
        _=>return Err(Error::BadRequest),
    };
    if !changed { return Ok(false); }
    let completed=value>=target;
    dao::save_state(tx,character,&achievement,value,completed.then_some(at),sequence).await?;
    outbox.notify_gateway(wire::progressed_notice(character,&achievement,&progress)?);
    let mut points=0u32;
    let mut reached=false;
    for milestone in &definition.milestones {
        let plan=sde.achievement_policy.settlement(&achievement,&milestone.id).ok_or_else(||Error::Internal(anyhow::anyhow!("missing achievement settlement plan")))?;
        if value>=milestone.target && dao::reach(tx,character,0,&achievement,&milestone.id,at,plan.points).await? {
            reached=true;
            points=points.checked_add(plan.points).ok_or(Error::Conflict)?;
            earn(tx,sde,character,0,&achievement,&milestone.id,&milestone.rewards,at).await?;
            outbox.notify_gateway(wire::achievement_milestone_notice(character,&achievement,&milestone.id)?);
        }
    }
    if reached {
        if points!=0 {
            let total=dao::character_score(tx,character).await?.ok_or(Error::NotFound)?.checked_add(points).ok_or(Error::Conflict)?;
            dao::save_total_score(tx,character,total).await?;
        }
        for category in ancestors(sde,definition.parent)? {
            let score=dao::category_score(tx,character,&category).await?.checked_add(points).ok_or(Error::Conflict)?;
            if points!=0 {
                dao::save_category_score(tx,character,&category,score).await?;
                outbox.notify_gateway(wire::category_progressed_notice(character,&category,score)?);
            }
            category_milestones(tx,outbox,sde,character,&category,score,at).await?;
        }
    }
    if completed { outbox.notify_gateway(wire::completed_notice(character,&achievement)?); }
    Ok(completed)
}
async fn successors(tx: &Transaction<'_>, outbox: &mut Outbox, sde: &Sde, character: i64, completed: Uuid, at: i64, natural: bool) -> Result<(), Error> {
    use infinity_sde::achievement_policy::{Fact, FactParameter, FactValue, ContributionProgress};
    let mut pending=vec![completed];
    while let Some(completed)=pending.pop() {
        let value=FactValue { value_type:"achievement".into(),value:infinity_content::uuid_text::format(&completed) };
        let fact=Fact { kind:"AchievementCompleted".into(),amount:1,parameters:vec![FactParameter { key:"achievement".into(),values:vec![value.clone()] }],member:Some(value) };
        for contribution in sde.achievement_policy.contributions(&fact) {
            let progress=match contribution.progress {
                ContributionProgress::Cumulative(value)=>AdminProgress::Cumulative(value),
                ContributionProgress::Members(members)=>{
                    let mut values=Checklist::new();
                    for member in members { values.entry(member.value_type).or_default().insert(member.value); }
                    AdminProgress::Checklist(values)
                }
            };
            if apply_delta(tx,outbox,sde,character,contribution.achievement,progress,at,natural).await? { pending.push(contribution.achievement); }
        }
    }
    Ok(())
}
pub(crate) async fn apply_in(tx: &Transaction<'_>, outbox: &mut Outbox, sde: &Sde, character: i64, achievement: Uuid, progress: AdminProgress, at: i64) -> Result<(), Error> {
    if let AdminProgress::Checklist(_) = &progress {
        if !matches!(sde.achievements.achievement(&achievement).ok_or(Error::NotFound)?.mode,ProgressMode::Checklist { .. }) { return Err(Error::BadRequest); }
    }
    if apply_delta(tx,outbox,sde,character,achievement,progress,at,false).await? {
        successors(tx,outbox,sde,character,achievement,at,false).await?;
    }
    Ok(())
}
pub(crate) async fn apply_natural_in(tx: &Transaction<'_>, outbox: &mut Outbox, sde: &Sde, character: i64, achievement: Uuid, progress: AdminProgress, at: i64) -> Result<bool, Error> {
    let completed=apply_delta(tx,outbox,sde,character,achievement,progress,at,true).await?;
    if completed { successors(tx,outbox,sde,character,achievement,at,true).await?; }
    Ok(completed)
}
pub(crate) async fn reset_in(tx: &Transaction<'_>, outbox: &mut Outbox, sde: &Sde, character: i64, achievement: Option<Uuid>, at: i64) -> Result<(), Error> {
    let affected=if let Some(id)=achievement {
        let definition=sde.achievements.achievement(&id).ok_or(Error::NotFound)?;
        dao::ensure_state(tx,character,&id).await?;
        ancestors(sde,definition.parent)?
    } else { sde.achievements.categories().map(|category|category.id).collect() };
    dao::reset(tx,character,achievement.as_ref(),&affected,at).await?;
    let mut scores=BTreeMap::<Uuid,u32>::new();
    let mut total=0u32;
    for milestone in dao::achievement_milestones(tx,character).await? {
        total=total.checked_add(milestone.points).ok_or(Error::Conflict)?;
        let definition=sde.achievements.achievement(&milestone.source).ok_or(Error::NotFound)?;
        for category in ancestors(sde,definition.parent)? { let score=scores.entry(category).or_default(); *score=score.checked_add(milestone.points).ok_or(Error::Conflict)?; }
    }
    dao::save_total_score(tx,character,total).await?;
    for category in affected {
        let score=scores.get(&category).copied().unwrap_or(0);
        dao::save_category_score(tx,character,&category,score).await?;
        outbox.notify_gateway(wire::category_progressed_notice(character,&category,score)?);
        // Existing unrelated achievements can still satisfy a category after
        // reset. Re-establish its entitlement without duplicating paid claims.
        category_milestones(tx,outbox,sde,character,&category,score,at).await?;
    }
    Ok(())
}
