//! Request routing for requestBroker.py and its feature messengers.
//! Uses descriptors, CDN data and DAO-backed handlers; unknown requests retain
//! the existing fallback behavior and do not claim future feature methods.
use prost_reflect::DynamicMessage;
use super::{context::HandlerContext, achievements, character_titles, space_content, career_goals, insurgency, characters, plex, skill_plans, ship_cosmetics, error::GatewayError, message::{message, response_name}};

#[derive(Clone, Copy)]
enum Route {
    AchievementDefinition,
    Achievement,
    CharacterTitleDefinition,
    CharacterTitle,
    CharacterTitleAdmin,
    SpaceContent,
    CareerGoalDefinitions,
    CareerGoalStates,
    Corruption,
    Suppression,
    CharacterNamesByUser,
    Plex,
    PersonalSkillPlan,
    PersonalMilestone,
    CorporationSkillPlan,
    CorporationMilestone,
    ShipCosmetics,
}

const CLAIMS: &[(&str, Route)] = &[
    ("eve_public.achievement.definition.api.cdn.GetLatestRequest", Route::AchievementDefinition),
    ("eve_public.achievement.api.GetRequest", Route::Achievement),
    ("eve_public.achievement.category.api.GetRequest", Route::Achievement),
    ("eve_public.achievement.showcase.api.GetCharacterScoreRequest", Route::Achievement),
    ("eve_public.achievement.reward.api.GetUnclaimedRequest", Route::Achievement),
    ("eve_public.achievement.reward.api.ClaimRequest", Route::Achievement),
    ("eve_public.achievement.api.admin.ResetAllRequest", Route::Achievement),
    ("eve_public.achievement.api.admin.AddProgressRequest", Route::Achievement),
    ("eve_public.achievement.api.admin.CompleteRequest", Route::Achievement),
    ("eve_public.achievement.api.admin.ResetRequest", Route::Achievement),
    ("eve_public.cosmetic.character.title.definition.api.GetLatestRequest", Route::CharacterTitleDefinition),
    ("eve_public.cosmetic.character.title.api.GetOwnedRequest", Route::CharacterTitle),
    ("eve_public.cosmetic.character.title.api.GetEquippedForCharacterRequest", Route::CharacterTitle),
    ("eve_public.cosmetic.character.title.api.EquipRequest", Route::CharacterTitle),
    ("eve_public.cosmetic.character.title.api.UnequipRequest", Route::CharacterTitle),
    ("eve_public.cosmetic.character.title.api.admin.GrantRequest", Route::CharacterTitleAdmin),
    ("eve_public.cosmetic.character.title.api.admin.RevokeRequest", Route::CharacterTitleAdmin),
    ("eve_public.space.api.cdn.GetUpdateRequest", Route::SpaceContent),
    ("eve_public.career.goal.api.GetDefinitionsRequest", Route::CareerGoalDefinitions),
    ("eve_public.career.goal.api.GetAllRequest", Route::CareerGoalStates),
    ("eve_public.pirate.corruption.api.GetStageThresholdsRequest", Route::Corruption),
    ("eve_public.pirate.suppression.api.GetStageThresholdsRequest", Route::Suppression),
    ("eve_public.character.GetNamesByUserRequest", Route::CharacterNamesByUser),
    ("eve_public.plex.vault.api.BalanceRequest", Route::Plex),
    ("eve_public.plex.vault.transaction.api.GetAllLoggedForUserRequest", Route::Plex),
    ("eve_public.plex.vault.transaction.api.GetLogRequest", Route::Plex),
    ("eve_public.plex.vault.transaction.api.GetStatisticsRequest", Route::Plex),
    ("eve_public.cosmetic.ship.api.GetRequest", Route::ShipCosmetics),
    ("eve_public.cosmetic.ship.api.GetAllInBubbleRequest", Route::ShipCosmetics),
    ("eve_public.character.skill.plan.CreateRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.GetAllRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.GetRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.GetSharedRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.GetActiveRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.SetActiveRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.DeleteRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.SetNameRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.SetDescriptionRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.SetSkillRequirementsRequest", Route::PersonalSkillPlan),
    ("eve_public.character.skill.plan.milestone.GetAllRequest", Route::PersonalMilestone),
    ("eve_public.character.skill.plan.milestone.CreateRequest", Route::PersonalMilestone),
    ("eve_public.character.skill.plan.milestone.DeleteRequest", Route::PersonalMilestone),
    ("eve_public.character.skill.plan.milestone.SetDescriptionRequest", Route::PersonalMilestone),
    ("eve_public.corporation.skill.plan.GetAllRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.GetRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.GetSharedRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.CreateRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.DeleteRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.SetNameRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.SetDescriptionRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.SetSkillRequirementsRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.SetCategoryRequest", Route::CorporationSkillPlan),
    ("eve_public.corporation.skill.plan.milestone.GetAllRequest", Route::CorporationMilestone),
    ("eve_public.corporation.skill.plan.milestone.CreateRequest", Route::CorporationMilestone),
    ("eve_public.corporation.skill.plan.milestone.DeleteRequest", Route::CorporationMilestone),
    ("eve_public.corporation.skill.plan.milestone.SetDescriptionRequest", Route::CorporationMilestone),
];

pub(crate) fn is_implemented(name: &str) -> bool {
    CLAIMS.iter().any(|(claim, _)| *claim == name)
}

pub(super) fn validate() -> anyhow::Result<()> {
    for &(name, _) in CLAIMS {
        anyhow::ensure!(message(name).is_some(), "missing request descriptor {name}");
        let response = response_name(name).expect("claimed request name");
        anyhow::ensure!(message(&response).is_some(), "missing response descriptor {response}");
    }
    plex::validate()?;
    ship_cosmetics::validate()?;
    character_titles::wire::validate()?;
    crate::services::daily_goals::wire::validate()?;
    Ok(())
}

pub(super) enum Dispatch { Unclaimed, Claimed(Result<DynamicMessage, GatewayError>) }

pub(super) async fn handle(ctx: &HandlerContext<'_>, name: &str, req: &DynamicMessage) -> Dispatch {
    let Some((_, route)) = CLAIMS.iter().find(|(claim, _)| *claim == name) else { return Dispatch::Unclaimed };
    let result = match route {
        Route::AchievementDefinition => achievements::definition::handle(ctx, name).map_err(GatewayError::Internal),
        Route::Achievement => achievements::handle(ctx, name, req).await,
        Route::CharacterTitleDefinition => character_titles::definition::handle(ctx, name).map_err(GatewayError::Internal),
        Route::CharacterTitle => character_titles::api::handle(ctx, name, req).await,
        Route::CharacterTitleAdmin => character_titles::admin::handle(ctx, name, req).await,
        Route::SpaceContent => space_content::handle(ctx, name).map_err(GatewayError::Internal),
        Route::CareerGoalDefinitions => career_goals::career_goal_definitions().map_err(GatewayError::Internal),
        Route::CareerGoalStates => career_goals::career_goal_states().map_err(GatewayError::Internal),
        Route::Corruption => insurgency::corruption::handle(name).map_err(GatewayError::Internal),
        Route::Suppression => insurgency::suppression::handle(name).map_err(GatewayError::Internal),
        Route::CharacterNamesByUser => characters::names_by_user(ctx).await,
        Route::Plex => plex::handle(ctx, name, req).await,
        Route::PersonalSkillPlan => skill_plans::personal::skill_plan(ctx, name, req).await,
        Route::PersonalMilestone => skill_plans::personal_milestones::handle(ctx, name, req).await,
        Route::CorporationSkillPlan => skill_plans::corporation::handle(ctx, name, req).await,
        Route::CorporationMilestone => skill_plans::corporation_milestones::handle(ctx, name, req).await,
        Route::ShipCosmetics => ship_cosmetics::handle(ctx, name, req).await,
    };
    Dispatch::Claimed(result)
}

#[cfg(all(test, feature = "tests-gateway"))] mod tests;
