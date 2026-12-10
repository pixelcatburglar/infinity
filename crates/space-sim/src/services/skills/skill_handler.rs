//! Bound skillHandler calls used by `eve/client/script/ui/services/skillsvc.py`.
//! Uses game.skills, game.skill_queue, game.characters, game.items and startup
//! SDE data through the training, augmentation and attribute helpers.
//! History, remaps and augmentations are persisted; penalties remain fixed answers.
//! `CharStartTrainingSkill` accepts an accessible unlearned book item and its
//! location (`skillsvc.py:763-767`); learned skills have no item identity here.
//! Direct skill purchases use imported availability and prices without prerequisites.
//! Injector diminishing and rounding are server policy, not a native algorithm.
//! Special crate skill bundle metadata uses the validated authored catalogue.
use super::*;
use super::attributes::character_attributes;
use super::training::save_queue;
use infinity_social::skills::training::{queue_list, queue_value};
use infinity_social::skills::view::skills_dict;
use crate::client::short;
use marshal::Value;
use tracing::warn;
use infinity_social::skills::{brain_reads, history, view};


pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let me = c.session.int("charid").unwrap_or(0);
    let r = match (call.service, call.method) {
        (SKILL_HANDLER, "GetSkills") => skills_dict(&c.db, &c.sde, me).await,
        (SKILL_HANDLER, "GetAllSkills") => view::all_skills_dict(&c.db, &c.sde, me).await,
        // [(typeID, pointChange)] since the last login
        (SKILL_HANDLER, "GetSkillChangesForISIS") => Ok(Value::list([])),
        (SKILL_HANDLER, "GetSkillBundleInfo") => infinity_economy::crates::special::metadata(&c.sde, call, false),
        (SKILL_HANDLER, "CheckAndSendNotifications") => Ok(Value::None),
        (SKILL_HANDLER, "GetSkillQueueAndFreePoints") => view::queue_and_free_points(&c.db, &infinity_service::identity::Identity::from_session(&c.session)).await,
        (SKILL_HANDLER, "GetSkillQueue") => queue_list(&infinity_service::identity::Identity::from_session(&c.session), &c.db).await.map(|q| queue_value(&q)),
        (SKILL_HANDLER, "SaveNewQueue") => {
            let activate = call.kwargs.get("activate").or_else(|| call.args.get(1)).map(|v| v.as_int() != Some(0)).unwrap_or(true);
            save_queue(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, &c.sde, call.args.first().unwrap_or(&Value::None), activate, true, |n| crate::services::effects::online::dispatch_notification(n, &c.world, &c.notify_tx, c.session.int("charid"))).await.map(|()| Value::None)
        }
        (SKILL_HANDLER, "AbortTraining") => match save_queue(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, &c.sde, &Value::Dict(vec![]), false, false, |n| crate::services::effects::online::dispatch_notification(n, &c.world, &c.notify_tx, c.session.int("charid"))).await {
            Ok(()) => Ok(Value::None),
            Err(e) => Err(e),
        },
        (SKILL_HANDLER, "GetFreeSkillPoints") => view::free_points(&c.db, me).await,
        (SKILL_HANDLER, "ApplyFreeSkillPoints") => super::free_points::apply(c, me, call.args).await,
        (SKILL_HANDLER, "HandleSkillRapidLicences") => super::rapid_licences::handle(c, call).await,
        (SKILL_HANDLER, "GetFreeSkillPointsAppliedToQueue") => super::free_points::preview_queue(c, me).await,
        (SKILL_HANDLER, "GetFreeSkillPointsAppliedToSkills") => super::free_points::preview_skills(c, me, call.args.first().unwrap_or(&Value::List(vec![]))).await,
        (SKILL_HANDLER, "ApplyFreeSkillPointsToQueue") => super::free_points::apply_queue(c, me).await.map(|_| Value::None),
        (SKILL_HANDLER, "ApplyFreeSkillPointsToSkills") => super::free_points::apply_skills(c, me, call.args.first().unwrap_or(&Value::List(vec![]))).await.map(|_| Value::None),
        (SKILL_HANDLER, "CharStartTrainingSkill") => super::books::start_training(c, me, call.args).await,
        (SKILL_HANDLER, "PurchaseSkills") => super::purchase::purchase(c, me, call.args, call.kwargs).await,
        (SKILL_HANDLER, "GetSkillPoints") => view::total_points(&c.db, me).await,
        (SKILL_HANDLER, "GetAttributes") => character_attributes(c, me)
            .await
            .map(|a| Value::Dict(a.into_iter().map(|(k, v)| (Value::Int(k), Value::Float(v))).collect())),
        (SKILL_HANDLER, "GetBoosters") => brain_reads::get_boosters(&c.db, me).await,
        (SKILL_HANDLER, "GetImplants") => brain_reads::get_implants(&c.db, me).await,
        (SKILL_HANDLER, "GetSkillHistory") => history::get(&c.db, me, call.kwargs.get("maxresults").or_else(|| call.args.first())).await,
        (SKILL_HANDLER, "GetPenaltySkillPoints") => Ok(Value::Int(0)),
        (SKILL_HANDLER, "GetDiminishedSpFromInjectors") => super::trading::quote(c, me, call.args).await,
        (SKILL_HANDLER, "CheckInjectionConstraints") => super::trading::inject(c, me, call.args, true).await,
        (SKILL_HANDLER, "InjectSkillpoints") => super::trading::inject(c, me, call.args, false).await,
        (SKILL_HANDLER, "SplitSkillInjector") => super::trading::convert(c, me, call.args, true).await,
        (SKILL_HANDLER, "CombineSkillInjector") => super::trading::convert(c, me, call.args, false).await,
        (SKILL_HANDLER, "ExtractSkills") => super::trading::extract(c, me, call.args).await,
        (SKILL_HANDLER, "GetRespecInfo") => super::respec::get(c, me).await,
        (SKILL_HANDLER, "RespecCharacter") => super::respec::apply(c, me, call.args.first().unwrap_or(&Value::None)).await,
        (SKILL_HANDLER, m) => {
            warn!(target: "infinity_server::services::skills::skill_handler",
                user = c.login.user_id,
                "UNHANDLED skillHandler::{m} args={} kwargs={}",
                short(&marshal::Value::Tuple(call.args.to_vec())),
                short(call.kwargs)
            );
            Ok(Value::None)
        }
        _ => return None,
    };
    Some(r)
}