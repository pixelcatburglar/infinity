//! Exact freelance draft normalization, immutable quote comparison and shared plans.
//! Prices/limits come from the retained authored package; arithmetic uses the one
//! project amount helper. No wallet writes, authorization or project state live here.
use infinity_core::{isk::IskAmount,consts::FILETIME_DAY};
use crate::{gateway::freelance_projects::model::{Draft,Access},services::projects::{Error,model as kernel}};
use super::{PinnedPolicy,normalize,engine};
use engine::model::{Draft as EngineDraft,Expiry,RewardPool};
/// Original goal public PAYMENT_PERIOD_CONTRIBUTION, reused by the shared pool engine.
const PAYMENT_PERIOD_CONTRIBUTION:i32=1;
#[derive(Clone,Debug)]
pub(crate) struct PreparedCreate{pub engine_draft:EngineDraft,pub fee:IskAmount,pub base_fee:IskAmount,pub broadcasting_fee:IskAmount}
pub(crate) fn prepare_create(pin:&PinnedPolicy,draft:&Draft,at:i64)->Result<PreparedCreate,Error>{
 let definitions=pin.freelance_projects().ok_or(Error::Unavailable)?;
 if draft.target_progress==0{return Err(Error::Invalid)}
 let deadline=draft.deadline.ok_or(Error::Invalid)?;let due=kernel::filetime(deadline)?;
 let duration=due.checked_sub(at).filter(|v|*v>0).ok_or(Error::Invalid)?;
 if duration>infinity_core::time::filetime_ticks_from_seconds(definitions.limits.max_project_duration.seconds){return Err(Error::Invalid)}
 let modifiers=draft.modifiers.as_ref().ok_or(Error::Invalid)?;let restrictions=draft.restrictions.as_ref().ok_or(Error::Invalid)?;
 if restrictions.max_committed_participants==0||restrictions.max_committed_participants>definitions.limits.max_committed_participants_per_project{return Err(Error::Invalid)}
 let ages=restrictions.age.as_ref().ok_or(Error::Invalid)?;
 use engine::model::Limit;
 let selected=|value:&Option<Limit>|matches!(value,Some(Limit::Unlimited(true)))||matches!(value,Some(Limit::Limited(n)) if *n>0);
 if !selected(&modifiers.per_participant)||!selected(&modifiers.per_contribution)||!matches!(modifiers.multiplier,Some(engine::model::Multiplier::Default(true))|Some(engine::model::Multiplier::Scalar(_))){return Err(Error::Invalid)}
 let age=|v:&Option<Limit>|->Result<Option<u64>,Error>{match v{Some(Limit::Unlimited(true))=>Ok(None),Some(Limit::Limited(v)) if *v<=u64::from(definitions.limits.max_character_age_days)=>Ok(Some(*v)),_=>Err(Error::Invalid)}};
 if let(Some(min),Some(max))=(age(&ages.minimum)?,age(&ages.maximum)?){if min>max{return Err(Error::Invalid)}}
 if !matches!(draft.access,Some(Access::Acl(_))|Some(Access::NoAcl(true))){return Err(Error::Invalid)}
 let locations=draft.broadcast_locations.as_ref().ok_or(Error::Invalid)?;
 if locations.len()>definitions.limits.max_broadcasting_locations_per_project as usize{return Err(Error::Invalid)}
 let mut unique=std::collections::BTreeSet::new();if locations.iter().any(|id|*id<=0||!unique.insert(*id)){return Err(Error::Invalid)}
 let configuration=draft.configuration.as_ref().ok_or(Error::Invalid)?;
 if configuration.version!=Some(definitions.version){return Err(Error::Conflict)}
 let method=definitions.methods.iter().find(|m|configuration.method.as_ref()==Some(&m.name)).ok_or(Error::Invalid)?;
 if !method.published{return Err(Error::Unavailable)}
 let configuration=normalize::configuration(configuration,definitions).map_err(|_|Error::Invalid)?;
 let reward=draft.reward.ok_or(Error::Invalid)?;reward.validate().map_err(|_|Error::Invalid)?;
 let engine_draft=EngineDraft{name:draft.name.clone(),description:draft.description.clone(),desired_progress:draft.target_progress,configuration,expiry:Some(Expiry::At(deadline)),participation:modifiers.per_participant.clone(),coverage:modifiers.per_contribution.clone(),multiplier:modifiers.multiplier.clone(),career:draft.career,initial_progress:0,rewards:Vec::new(),reward_pools:vec![RewardPool{period:PAYMENT_PERIOD_CONTRIBUTION,amount:Some(reward)}]};
 let plan=engine::policy::prepare_create(pin,&engine_draft,at)?;if !plan.enabled{return Err(Error::Unavailable)}if !plan.valid{return Err(Error::Invalid)}
 // Charge whole commenced days; FILETIME preserves the exact positive remainder.
 let days=u64::try_from(duration/FILETIME_DAY+i64::from(duration%FILETIME_DAY!=0)).map_err(|_|Error::Invalid)?;
 let base_fee=kernel::floor_amount(definitions.prices.base_fee_per_day.nanounits(),days)?;
 let locations=u64::try_from(locations.len()).map_err(|_|Error::Invalid)?;
 let broadcasting_fee=kernel::floor_amount(definitions.prices.broadcasting_fee_per_day_per_location.nanounits(),days.checked_mul(locations).ok_or(Error::Invalid)?)?;
 let fee=base_fee.checked_add(broadcasting_fee).ok_or(Error::Invalid)?;
 let deposit_nanos=reward.nanounits().checked_mul(i128::from(draft.target_progress)).ok_or(Error::Invalid)?;
 let amount_nanos=|amount:IskAmount|->Result<i128,Error>{let (units,nanos)=amount.split_precision().ok_or(Error::Invalid)?;Ok(engine::model::Currency{units,nanos}.nanounits())};
 let base_nanos=amount_nanos(base_fee)?;let broadcasting_nanos=amount_nanos(broadcasting_fee)?;
 let total_nanos=base_nanos.checked_add(broadcasting_nanos).and_then(|v|v.checked_add(deposit_nanos)).ok_or(Error::Invalid)?;
 let quote=draft.expected_cost.as_ref().ok_or(Error::Invalid)?;
 // The client quotes exact units/nanos before the pool's final cent floor.
 // Never compare that quote to the rounded reserve or silently accept stale prices.
 let quoted=|c:engine::model::Currency,expected:i128|->Result<(),Error>{c.validate().map_err(|_|Error::Invalid)?;let canonical=kernel::currency(expected)?;if c!=canonical{return Err(Error::Conflict)}Ok(())};
 quoted(quote.base_fee,base_nanos)?;quoted(quote.broadcasting_fee,broadcasting_nanos)?;quoted(quote.reward_deposit,deposit_nanos)?;quoted(quote.total_cost,total_nanos)?;
 Ok(PreparedCreate{engine_draft,fee,base_fee,broadcasting_fee})
}
