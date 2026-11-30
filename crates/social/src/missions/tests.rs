use super::*;

#[test]
fn template_kinds_match_epic_and_basic_missions() {
    assert_eq!(Kind::of_template("agent.missionTemplatizedContent_EpicArcTalkToAgentMission"), Kind::Talk);
    assert_eq!(Kind::of_template("agent.missionTemplatizedContent_BasicKillMission"), Kind::Kill);
}
