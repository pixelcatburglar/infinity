//! Typed business projection of the verified ACHV source.
//! Mirrors achievement model progress and reward unions. All strings borrow the
//! original CDN bytes; runtime state and policy are deliberately absent.
use std::collections::BTreeMap;
use anyhow::{Context, Result};
use super::format as f;

pub type Id = [u8; infinity_core::consts::UUID_LEN];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind { Goals, Challenges, TimeLimited }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressMode {
    Cumulative,
    Checklist { target_parameter: &'static str },
    Set { target_value_type: &'static str },
}
pub struct MethodParameter {
    pub key: &'static str,
    pub parameter_type: &'static str,
    pub accepted_value_types: Vec<&'static str>,
    pub optional: bool,
}
pub struct Method {
    pub id: &'static str,
    pub mode: ProgressMode,
    pub parameters: Vec<MethodParameter>,
}
pub struct Matcher { pub value_type: &'static str, pub values: Vec<&'static str> }
pub struct Parameter { pub key: &'static str, pub matchers: Vec<Matcher> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RewardPayload {
    Isk(u64), Sp(u64), Item { type_id: u32, quantity: u64 }, Title(Id),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reward { pub id: Id, pub payload: RewardPayload }
pub struct AchievementMilestone {
    pub id: Id, pub target: u64, pub category_points: u32, pub rewards: Vec<Reward>,
}
pub struct CategoryMilestone { pub id: Id, pub target: u32, pub rewards: Vec<Reward> }
pub struct Achievement {
    pub id: Id, pub parent: Id, pub method_id: &'static str,
    pub mode: ProgressMode, pub parameters: Vec<Parameter>,
    pub milestones: Vec<AchievementMilestone>,
    pub release_unix_ms: Option<i64>, pub expiration_unix_ms: Option<i64>,
    pub archived: bool,
}
pub struct Category {
    pub id: Id, pub parent: Option<Id>, pub root: RootKind,
    pub children: Vec<Id>, pub achievements: Vec<Id>,
    pub milestones: Vec<CategoryMilestone>,
}

#[derive(Default)]
pub(super) struct Projection {
    pub achievements: Vec<Achievement>,
    pub categories: Vec<Category>,
    pub methods: Vec<Method>,
    pub achievement_index: BTreeMap<Id, usize>,
    pub category_index: BTreeMap<Id, usize>,
    pub method_index: BTreeMap<&'static str, usize>,
}
fn text(value: Option<&'static str>) -> Result<&'static str> { value.context("missing verified achievement field") }
fn id(value: Option<&str>) -> Result<Id> {
    crate::uuid_text::parse(value.context("missing achievement UUID")?, crate::uuid_text::Case::Either).context("invalid achievement UUID")
}
fn unix_ms(value: Option<i64>) -> Result<Option<i64>> {
    use infinity_core::{consts::{FILETIME_SECOND, FILETIME_UNIX_EPOCH}, time::MILLISECONDS_PER_SECOND};
    if let Some(ms) = value {
        ms.checked_mul(FILETIME_SECOND / MILLISECONDS_PER_SECOND)
            .and_then(|ticks| ticks.checked_add(FILETIME_UNIX_EPOCH)).context("achievement date exceeds FILETIME range")?;
    }
    Ok(value)
}
fn mode(method: f::ContributionMethodDefinition<'static>) -> Result<ProgressMode> {
    Ok(match method.progress_type() {
        f::ProgressConfig::CumulativeMode => ProgressMode::Cumulative,
        f::ProgressConfig::ChecklistMode => ProgressMode::Checklist {
            target_parameter: text(method.progress_as_checklist_mode().context("missing checklist")?.target_parameter())?,
        },
        f::ProgressConfig::SetMode => ProgressMode::Set {
            target_value_type: text(method.progress_as_set_mode().context("missing set")?.target_value_type())?,
        },
        _ => anyhow::bail!("invalid verified achievement progress mode"),
    })
}
fn reward(value: f::Reward<'static>) -> Result<Reward> {
    let payload = match value.payload_type() {
        f::RewardPayload::IskReward => RewardPayload::Isk(value.payload_as_isk_reward().context("missing ISK")?.quantity()),
        f::RewardPayload::SpReward => RewardPayload::Sp(value.payload_as_sp_reward().context("missing SP")?.quantity()),
        f::RewardPayload::ItemReward => {
            let item = value.payload_as_item_reward().context("missing item")?;
            RewardPayload::Item { type_id: item.type_id(), quantity: item.quantity() }
        },
        f::RewardPayload::TitleReward => RewardPayload::Title(id(value.payload_as_title_reward().context("missing title")?.title_id())?),
        _ => anyhow::bail!("invalid verified achievement reward"),
    };
    Ok(Reward { id: id(value.id())?, payload })
}
fn rewards(values: Option<flatbuffers::Vector<'static, flatbuffers::ForwardsUOffset<f::Reward<'static>>>>) -> Result<Vec<Reward>> {
    values.into_iter().flatten().map(reward).collect()
}
impl Projection {
    pub fn build(root: f::AchievementData<'static>) -> Result<Self> {
        let mut result = Self::default();
        for method in root.contribution_methods().into_iter().flatten() {
            let mut parameters = Vec::new();
            for parameter in method.parameters().into_iter().flatten() {
                parameters.push(MethodParameter {
                    key: text(parameter.key())?, parameter_type: text(parameter.type_())?,
                    accepted_value_types: parameter.accepted_value_types().into_iter().flatten().collect(),
                    optional: parameter.optional(),
                });
            }
            let method = Method { id: text(method.id())?, mode: mode(method)?, parameters };
            result.method_index.insert(method.id, result.methods.len());
            result.methods.push(method);
        }
        for (root, kind) in [(root.goals(), RootKind::Goals), (root.challenges(), RootKind::Challenges), (root.time_limited(), RootKind::TimeLimited)] {
            if let Some(root) = root { result.category(root, None, kind)?; }
        }
        Ok(result)
    }
    fn category(&mut self, value: f::Category<'static>, parent: Option<Id>, root: RootKind) -> Result<()> {
        let category_id = id(value.id())?;
        let milestones = value.milestones().into_iter().flatten().map(|milestone| Ok(CategoryMilestone {
            id: id(milestone.id())?, target: milestone.target(), rewards: rewards(milestone.rewards())?,
        })).collect::<Result<Vec<_>>>()?;
        let mut achievements = Vec::new();
        for value in value.achievements().into_iter().flatten() {
            let achievement_id = id(value.id())?;
            let contribution = value.contribution().context("missing verified contribution")?;
            let method_id = text(contribution.method_id())?;
            let method = self.method_index.get(method_id).map(|index| &self.methods[*index]).context("missing verified method")?;
            let mut parameters = Vec::new();
            for parameter in contribution.parameters().into_iter().flatten() {
                let mut matchers = Vec::new();
                for matcher in parameter.matchers().into_iter().flatten() {
                    matchers.push(Matcher { value_type: text(matcher.value_type())?, values: matcher.values().into_iter().flatten().collect() });
                }
                parameters.push(Parameter { key: text(parameter.key())?, matchers });
            }
            let milestones = value.milestones().into_iter().flatten().map(|milestone| Ok(AchievementMilestone {
                id: id(milestone.id())?, target: milestone.target(), category_points: milestone.category_points(),
                rewards: rewards(milestone.rewards())?,
            })).collect::<Result<Vec<_>>>()?;
            self.achievement_index.insert(achievement_id, self.achievements.len());
            self.achievements.push(Achievement {
                id: achievement_id, parent: category_id, method_id, mode: method.mode, parameters, milestones,
                release_unix_ms: unix_ms(value.release_date_unix_ms())?, expiration_unix_ms: unix_ms(value.expiration_date_unix_ms())?, archived: value.archived(),
            });
            achievements.push(achievement_id);
        }
        let mut children = Vec::new();
        for child in value.categories().into_iter().flatten() { children.push(id(child.id())?); }
        self.category_index.insert(category_id, self.categories.len());
        self.categories.push(Category { id: category_id, parent, root, children, achievements, milestones });
        for child in value.categories().into_iter().flatten() { self.category(child, Some(category_id), root)?; }
        Ok(())
    }
}
