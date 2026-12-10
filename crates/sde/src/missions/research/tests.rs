use super::*;

#[test]
fn research_dialogue_fields_are_sorted_and_only_offer_redeemable_datacores() {
    let research = Research::from_rows(
        vec![
            AgentSkills { agent_id: 20, skills: vec![103, 102, 101, 102, 104] },
            AgentSkills { agent_id: 10, skills: vec![102] },
        ],
        vec![
            Datacore { skill_type_id: 102, type_id: 202 },
            Datacore { skill_type_id: 105, type_id: 205 },
            Datacore { skill_type_id: 101, type_id: 201 },
        ],
    );
    assert_eq!(research.skills(20), &[101, 102]);
    assert_eq!(research.skills(10), &[102]);
    assert!(research.skills(30).is_empty());
    assert_eq!(research.datacore(research.skills(20)[0]), Some(201));
    assert_eq!(research.datacore(research.skills(20)[1]), Some(202));
    assert_eq!(research.datacore(103), None);
    assert_eq!(research.datacore(104), None);
    assert_eq!(research.datacore(105), None);
    assert_eq!(research.agents().len(), 2);
    assert_eq!(research.datacores().len(), 2);
    assert_eq!(research.agents().map(|agent| agent.agent_id).collect::<Vec<_>>(), vec![10, 20]);
    for agent in research.agents() {
        assert!(agent.skills.iter().all(|skill| research.datacore(*skill).is_some()));
    }
}
