//! Achievement consumer registered with the existing durable progress Registry.
//! The platform locks its receipt and commits its ACK with these domain writes.
//! Pure compiled policy matches frozen source facts; fractional damage and ISK
//! carry remain exact per character/achievement, never per slice or fill.
use std::collections::BTreeMap;
use infinity_service::call::CallError;
use infinity_storage::{dao::achievements as dao, transaction::TxFuture};
use infinity_sde::{Sde, achievement_policy::ContributionProgress};
use crate::{db::{Transaction, outbox::Outbox}, progress::{ApplyError, DeliveryMode, DurableRegistration, EventEnvelope}};
use super::{AdminProgress, Checklist, Error, source::{self, Amount}, state};

pub fn registration() -> DurableRegistration {
    DurableRegistration { consumer_key:"achievements", kinds:source::KINDS, mode:DeliveryMode::Direct(handler) }
}
fn failure(error: Error) -> ApplyError {
    match error {
        Error::Database(error)=>error.into(),
        Error::Internal(error)=>CallError::Internal(error).into(),
        error=>ApplyError::Permanent(CallError::Internal(anyhow::anyhow!("achievement contribution: {error:?}"))),
    }
}
fn handler<'a,'tx>(tx:&'a Transaction<'tx>,outbox:&'a mut Outbox,sde:&'a Sde,envelope:&'a EventEnvelope)->TxFuture<'a,(),ApplyError> {
    Box::pin(async move {
        if envelope.origin!="server" && envelope.origin!="natural" { return Ok(()); }
        let mut characters=BTreeMap::<i64,Vec<source::SourceFact>>::new();
        for fact in source::normalize(envelope,sde).map_err(failure)? { characters.entry(fact.character).or_default().push(fact); }
        // Multi-party facts take character locks in ascending primary-key order.
        for (character,facts) in characters {
            let locked=dao::lock(tx,character).await?;
            for source in facts {
                if source.at<=locked.cutoff { continue; }
                for contribution in sde.achievement_policy.contributions(&source.fact) {
                    let id=contribution.achievement;
                    let definition=sde.achievements.achievement(&id).ok_or_else(||failure(Error::NotFound))?;
                    if !state::active(definition,source.at) { continue; }
                    let progress=match contribution.progress {
                        ContributionProgress::Members(members)=>{
                            let mut values=Checklist::new();
                            for member in members { values.entry(member.value_type).or_default().insert(member.value); }
                            AdminProgress::Checklist(values)
                        }
                        ContributionProgress::Cumulative(_)=>{
                            let units=match &source.amount {
                                Amount::Units(units)=>*units,
                                amount=>{
                                    dao::ensure_state(tx,character,&id).await?;
                                    let old=dao::state(tx,character,&id).await?.ok_or_else(||failure(Error::Conflict))?;
                                    if old.completed_at.is_some() || source.at<=old.cutoff { continue; }
                                    let target=definition.milestones.last().ok_or_else(||failure(Error::Conflict))?.target;
                                    let remaining=target.saturating_sub(old.value);
                                    match amount {
                                        Amount::Damage(increment)=>{
                                            let (units,remainder)=infinity_core::binary_amount::accumulate_capped(&old.binary_remainder,increment,remaining).map_err(|error|failure(Error::Internal(error)))?;
                                            dao::save_remainders(tx,character,&id,&remainder,old.isk_remainder).await?;
                                            units
                                        }
                                        Amount::Isk(increment)=>{
                                            let cents=u128::try_from(increment.cents()).map_err(|error|failure(Error::Internal(error.into())))?;
                                            let cents=cents.checked_add(u128::from(old.isk_remainder)).ok_or_else(||failure(Error::Conflict))?;
                                            // ISK's exact public coefficient uses one hundred cents per unit.
                                            let quantum=u128::try_from(infinity_core::isk::IskAmount::from_whole_isk(1).ok_or_else(||failure(Error::Conflict))?.cents()).map_err(|error|failure(Error::Internal(error.into())))?;
                                            let units=(cents/quantum).min(u128::from(remaining)) as u64;
                                            let remainder=if units==remaining { 0 } else { (cents%quantum) as u8 };
                                            dao::save_remainders(tx,character,&id,&old.binary_remainder,remainder).await?;
                                            units
                                        }
                                        Amount::Units(_)=>unreachable!(),
                                    }
                                }
                            };
                            AdminProgress::Cumulative(units)
                        }
                    };
                    state::apply_natural_in(tx,outbox,sde,character,id,progress,source.at).await.map_err(failure)?;
                }
            }
        }
        Ok(())
    })
}
