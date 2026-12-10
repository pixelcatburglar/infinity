//! Synthetic shared content fixtures, built with the production ACHV schema and loader.
//! No retail content values are copied. These constructors are unavailable in
//! production builds; callers retain fixture bytes in their own static OnceLock.
use crate::achievements::{achievement_generated as f, Achievements, Id};
use flatbuffers::{FlatBufferBuilder, WIPOffset};

fn uuid<'a>(builder: &mut FlatBufferBuilder<'a>, value: u8) -> WIPOffset<&'a str> {
    let mut id = [0; infinity_core::consts::UUID_LEN];
    id[infinity_core::consts::UUID_LEN - 1] = value;
    builder.create_string(&crate::uuid_text::format(&id))
}

/// Category 1; cumulative/checklist/set achievements 2/3/4. Achievement milestones
/// 5 and 15 belong to cumulative, 6/7 to checklist/set. Category milestones 8/13
/// target 1/2 points. SP rewards 9/14 grant 7/11 points. Final achievement
/// milestone 15 bundles ISK 10 (13), SP 16 (5), item 11 (i64::MAX + 1 units)
/// and title 12 (`title`). The first achievement milestone has no rewards.
/// Cumulative targets 1/2, checklist/set target 2. Every achievement milestone
/// awards one category point. StargateJumped has no location restriction.
/// The checklist requires completion of achievements 2 and 4.
/// Precision-only cumulative achievement 19 has milestone 20 at u64::MAX,
/// zero points and no reward; it is not a checklist prerequisite.
pub fn achievement_bytes(item_type: u32, title: Id) -> Vec<u8> {
    let mut b = FlatBufferBuilder::new();
    let sp = f::SpReward::create(&mut b, &f::SpRewardArgs { quantity: 7 });
    let id = uuid(&mut b, 9);
    let sp = f::Reward::create(&mut b, &f::RewardArgs { id: Some(id), payload_type: f::RewardPayload::SpReward, payload: Some(sp.as_union_value()), ..Default::default() });
    let sp = b.create_vector(&[sp]);
    let id = uuid(&mut b, 8);
    let category_first = f::CategoryMilestone::create(&mut b, &f::CategoryMilestoneArgs { id: Some(id), target: 1, rewards: Some(sp), ..Default::default() });
    let sp = f::SpReward::create(&mut b, &f::SpRewardArgs { quantity: 11 });
    let id = uuid(&mut b, 14);
    let sp = f::Reward::create(&mut b, &f::RewardArgs { id: Some(id), payload_type: f::RewardPayload::SpReward, payload: Some(sp.as_union_value()), ..Default::default() });
    let sp = b.create_vector(&[sp]);
    let id = uuid(&mut b, 13);
    let category_second = f::CategoryMilestone::create(&mut b, &f::CategoryMilestoneArgs { id: Some(id), target: 2, rewards: Some(sp), ..Default::default() });
    let category_milestones = b.create_vector(&[category_first, category_second]);

    let isk = f::IskReward::create(&mut b, &f::IskRewardArgs { quantity: 13 });
    let id = uuid(&mut b, 10);
    let isk = f::Reward::create(&mut b, &f::RewardArgs { id: Some(id), payload_type: f::RewardPayload::IskReward, payload: Some(isk.as_union_value()), ..Default::default() });
    let id = uuid(&mut b, 5);
    let first = f::AchievementMilestone::create(&mut b, &f::AchievementMilestoneArgs { id: Some(id), target: 1, category_points: 1, ..Default::default() });
    let item = f::ItemReward::create(&mut b, &f::ItemRewardArgs { type_id: item_type, quantity: (i64::MAX as u64) + 1 });
    let id = uuid(&mut b, 11);
    let item = f::Reward::create(&mut b, &f::RewardArgs { id: Some(id), payload_type: f::RewardPayload::ItemReward, payload: Some(item.as_union_value()), ..Default::default() });
    let title_id = b.create_string(&crate::uuid_text::format(&title));
    let title = f::TitleReward::create(&mut b, &f::TitleRewardArgs { title_id: Some(title_id) });
    let id = uuid(&mut b, 12);
    let title = f::Reward::create(&mut b, &f::RewardArgs { id: Some(id), payload_type: f::RewardPayload::TitleReward, payload: Some(title.as_union_value()), ..Default::default() });
    let sp = f::SpReward::create(&mut b, &f::SpRewardArgs { quantity: 5 });
    let id = uuid(&mut b, 16);
    let sp = f::Reward::create(&mut b, &f::RewardArgs { id: Some(id), payload_type: f::RewardPayload::SpReward, payload: Some(sp.as_union_value()), ..Default::default() });
    let final_rewards = b.create_vector(&[isk, sp, item, title]);
    let id = uuid(&mut b, 15);
    let last = f::AchievementMilestone::create(&mut b, &f::AchievementMilestoneArgs { id: Some(id), target: 2, category_points: 1, rewards: Some(final_rewards), ..Default::default() });
    let cumulative_milestones = b.create_vector(&[first, last]);
    let method_id = b.create_string("7be7520a-fdd1-51e0-b68a-778bd8f81451");
    let contribution = f::ContributionConfig::create(&mut b, &f::ContributionConfigArgs { method_id: Some(method_id), ..Default::default() });
    let id = uuid(&mut b, 2);
    let cumulative = f::Achievement::create(&mut b, &f::AchievementArgs { id: Some(id), contribution: Some(contribution), milestones: Some(cumulative_milestones), ..Default::default() });

    let id = uuid(&mut b, 6);
    let milestone = f::AchievementMilestone::create(&mut b, &f::AchievementMilestoneArgs { id: Some(id), target: 2, category_points: 1, ..Default::default() });
    let milestones = b.create_vector(&[milestone]);
    let v1 = uuid(&mut b, 2);
    let v2 = uuid(&mut b, 4);
    let values = b.create_vector(&[v1, v2]);
    let value_type = b.create_string("achievement");
    let matcher = f::MatcherValues::create(&mut b, &f::MatcherValuesArgs { value_type: Some(value_type), values: Some(values) });
    let matchers = b.create_vector(&[matcher]);
    let key = b.create_string("achievement");
    let parameter = f::ContributionParam::create(&mut b, &f::ContributionParamArgs { key: Some(key), matchers: Some(matchers) });
    let parameters = b.create_vector(&[parameter]);
    let method_id = b.create_string("5f290484-2864-5562-ab89-3e4f89e81464");
    let contribution = f::ContributionConfig::create(&mut b, &f::ContributionConfigArgs { method_id: Some(method_id), parameters: Some(parameters) });
    let id = uuid(&mut b, 3);
    let checklist = f::Achievement::create(&mut b, &f::AchievementArgs { id: Some(id), contribution: Some(contribution), milestones: Some(milestones), ..Default::default() });

    let id = uuid(&mut b, 7);
    let milestone = f::AchievementMilestone::create(&mut b, &f::AchievementMilestoneArgs { id: Some(id), target: 2, category_points: 1, ..Default::default() });
    let milestones = b.create_vector(&[milestone]);
    let method_id = b.create_string("0fd986fb-c415-563a-9f07-3cd5984fb49e");
    let contribution = f::ContributionConfig::create(&mut b, &f::ContributionConfigArgs { method_id: Some(method_id), ..Default::default() });
    let id = uuid(&mut b, 4);
    let set = f::Achievement::create(&mut b, &f::AchievementArgs { id: Some(id), contribution: Some(contribution), milestones: Some(milestones), ..Default::default() });
    let id = uuid(&mut b, 20);
    let milestone = f::AchievementMilestone::create(&mut b, &f::AchievementMilestoneArgs { id: Some(id), target: u64::MAX, ..Default::default() });
    let milestones = b.create_vector(&[milestone]);
    let method_id = b.create_string("7be7520a-fdd1-51e0-b68a-778bd8f81451");
    let contribution = f::ContributionConfig::create(&mut b, &f::ContributionConfigArgs { method_id: Some(method_id), ..Default::default() });
    let id = uuid(&mut b, 19);
    let precision = f::Achievement::create(&mut b, &f::AchievementArgs { id: Some(id), contribution: Some(contribution), milestones: Some(milestones), ..Default::default() });
    let achievements = b.create_vector(&[cumulative, checklist, set, precision]);
    let id = uuid(&mut b, 1);
    let category = f::Category::create(&mut b, &f::CategoryArgs { id: Some(id), achievements: Some(achievements), milestones: Some(category_milestones), ..Default::default() });

    let progress = f::CumulativeMode::create(&mut b, &f::CumulativeModeArgs {});
    let id = b.create_string("7be7520a-fdd1-51e0-b68a-778bd8f81451");
    let cumulative = f::ContributionMethodDefinition::create(&mut b, &f::ContributionMethodDefinitionArgs { id: Some(id), progress_type: f::ProgressConfig::CumulativeMode, progress: Some(progress.as_union_value()), ..Default::default() });
    let key = b.create_string("achievement");
    let accepted = b.create_vector(&[key]);
    let parameter = f::MethodParamDefinition::create(&mut b, &f::MethodParamDefinitionArgs { key: Some(key), type_: Some(key), accepted_value_types: Some(accepted), optional: true, ..Default::default() });
    let parameters = b.create_vector(&[parameter]);
    let progress = f::ChecklistMode::create(&mut b, &f::ChecklistModeArgs { target_parameter: Some(key) });
    let id = b.create_string("5f290484-2864-5562-ab89-3e4f89e81464");
    let checklist = f::ContributionMethodDefinition::create(&mut b, &f::ContributionMethodDefinitionArgs { id: Some(id), parameters: Some(parameters), progress_type: f::ProgressConfig::ChecklistMode, progress: Some(progress.as_union_value()), ..Default::default() });
    let key = b.create_string("location");
    let value_type = b.create_string("solarsystem");
    let accepted = b.create_vector(&[value_type]);
    let parameter = f::MethodParamDefinition::create(&mut b, &f::MethodParamDefinitionArgs { key: Some(key), type_: Some(key), accepted_value_types: Some(accepted), optional: true, ..Default::default() });
    let parameters = b.create_vector(&[parameter]);
    let progress = f::SetMode::create(&mut b, &f::SetModeArgs { target_value_type: Some(value_type) });
    let id = b.create_string("0fd986fb-c415-563a-9f07-3cd5984fb49e");
    let set = f::ContributionMethodDefinition::create(&mut b, &f::ContributionMethodDefinitionArgs { id: Some(id), parameters: Some(parameters), progress_type: f::ProgressConfig::SetMode, progress: Some(progress.as_union_value()), ..Default::default() });
    let methods = b.create_vector(&[cumulative, checklist, set]);
    let id = uuid(&mut b, 17);
    let time_limited = f::Category::create(&mut b, &f::CategoryArgs { id: Some(id), ..Default::default() });
    let id = uuid(&mut b, 18);
    let goals = f::Category::create(&mut b, &f::CategoryArgs { id: Some(id), ..Default::default() });
    let root = f::AchievementData::create(&mut b, &f::AchievementDataArgs { goals: Some(goals), challenges: Some(category), time_limited: Some(time_limited), contribution_methods: Some(methods) });
    f::finish_achievement_data_buffer(&mut b, root);
    b.finished_data().to_vec()
}

/// Verify caller-retained fixture bytes through the sole production loader.
pub fn achievements(bytes: &'static [u8]) -> Achievements {
    Achievements::load(crate::retail::CdnFile { data: bytes, version: (1, 0, 0) }).expect("valid synthetic ACHV fixture")
}
