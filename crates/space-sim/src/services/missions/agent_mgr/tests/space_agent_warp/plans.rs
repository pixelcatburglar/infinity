//! One pre-action expectation source for ordinary tests and retained native probes.
//! Values come from fixture identities, startup SDE and the client mission protocol;
//! no RPC reply or generated scene coordinate contributes an expected value.
use super::*;
use std::collections::BTreeMap;

pub(super) struct Plan { pub document:Json,pub returns:BTreeMap<String,Value> }
impl Plan {
    fn new()->Self {Self {document:json!({"records":[],"relations":[]}),returns:BTreeMap::new()}}
    fn record(&mut self,row:Json) {self.document["records"].as_array_mut().unwrap().push(row);}
    fn exact(&mut self,id:&str,method:&str,bound:Option<i64>,args:Vec<Value>,value:Value) {
        let expected=if method=="GetCompletedCareerAgentIDs" {Json::Null}else{typed(&value)};
        self.rpc(id,method,bound,args,expected);
        self.returns.insert(id.into(),value);
    }
    fn rpc(&mut self,id:&str,method:&str,bound:Option<i64>,args:Vec<Value>,expected:Json) {
        self.record(json!({"id":id,"kind":"rpc","service":"agentMgr","method":method,"bound_agent":bound,
            "args":capture::primitive(&Value::Tuple(args)),"kwargs":{},"outcome":"return","expected":expected}));
    }
    fn refusal(&mut self,id:&str,method:&str,bound:Option<i64>,args:Vec<Value>,text:&str) {
        self.record(json!({"id":id,"kind":"rpc","service":"agentMgr","method":method,"bound_agent":bound,
            "args":capture::primitive(&Value::Tuple(args)),"kwargs":{},"outcome":"user_error",
            "error":{"message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
                "params":typed(&Value::dict([("notify",Value::unicode(text))]))}}));
    }
    fn state(&mut self,id:&str) {self.record(json!({"id":id,"kind":"state"}));}
    fn agent(&mut self,key:&str,rig:&Rig,id:i64) {
        let data=rig.sde.agents_in_space.get(id).unwrap();let npc=agent(id).unwrap();
        self.document[key]=json!({"agent_id":id,"system_id":data.solar_system_id,"type_id":data.type_id,"owner_id":npc.corp_id});
    }
}
fn typed(value:&Value)->Json {
    match value {
        Value::None=>json!({"type":"literal","value":null}),Value::Bool(v)=>json!({"type":"literal","value":v}),
        Value::Int(v)=>json!({"type":"integer","value":v}),Value::Float(v)=>json!({"type":"literal","value":v}),
        Value::Tuple(items)=>json!({"type":"tuple","items":items.iter().map(typed).collect::<Vec<_>>()}),
        Value::List(items)=>json!({"type":"list","items":items.iter().map(typed).collect::<Vec<_>>()}),
        Value::Dict(items)=>json!({"type":"dict","fields":items.iter().map(|(k,v)|(k.as_text().unwrap().into_owned(),typed(v))).collect::<serde_json::Map<_,_>>()}),
        value=>json!({"type":"string","value":value.as_text().expect("authored primitive string")}),
    }
}
pub(super) fn station(rig:&Rig)->i64 {
    agents().values().filter(|a|rig.sde.map.station(a.station_id).is_some_and(|s|s.type_id.is_some()&&s.solar_system_id.is_some()))
        .map(|a|a.id).min().expect("stable station agent")
}
fn homebase_args()->Vec<Value> {vec![Value::str("agenthomebase"),Value::Int(0),Value::Float(0.0),Value::Bool(false)]}
fn wrapper(fact:&str)->Json {json!({"type":"space_location","fact":fact,"solar_system_type":TYPE_SOLAR_SYSTEM})}
pub(super) fn success(rig:&Rig,journal:&Rig,mission:i32)->Plan {
    let mut p=Plan::new();let (a,b,ja)=(rig.agents[0],rig.agents[1],journal.agents[0]);
    p.agent("agent",rig,a);p.agent("other_agent",rig,b);p.agent("journal_agent",journal,ja);
    for (id,bound) in [("first_warp",a),("concurrent_b_warp",b),("repeat_warp",a),("concurrent_a_warp",a),("concurrent_same_agent",a)] {
        p.exact(id,"WarpToAgentInSpace",Some(bound),vec![],Value::None);
    }
    for id in ["first","repeat","concurrent_a","concurrent_b","scene","warp","cold","journal_first","cleanup_keys"] {p.state(id);}
    p.rpc("wrapper","GetAgentLocationWrap",Some(a),vec![],wrapper("first.observed"));
    p.exact("system","GetSolarSystemOfAgent",None,vec![Value::Int(a)],Value::Int(rig.system));
    p.exact("homebase","WarpToLocation",Some(a),homebase_args(),Value::None);
    let data=journal.sde.missions.get(mission).expect("independent static epic mission");
    assert!(!data.template.as_deref().unwrap_or_default().ends_with("AgentInteractionMission"));
    let says=Value::tuple([Value::Int(data.message("messages.mission.briefing").unwrap_or(0)),Value::Int(i64::from(mission))]);
    let actions=Value::list([Value::tuple([Value::Int(ACT_ACCEPT),Value::Int(BTN_ACCEPT)]),
        Value::tuple([Value::Int(ACT_DECLINE),Value::Int(BTN_DECLINE)])]);
    let last=Value::dict([("missionCompleted",Value::Bool(false)),("missionDeclined",Value::Bool(false)),
        ("missionQuit",Value::Bool(false)),("missionCantReplay",Value::None),("loyaltyPoints",Value::Int(0))]);
    // Authored client shape, deliberately not dialogue::view/conversation.
    let conversation=Value::tuple([Value::tuple([says,actions]),last]);
    p.exact("journal_request","DoAction",Some(ja),vec![Value::Int(ACT_REQUEST)],conversation);
    p.rpc("journal","GetMyJournalDetails",Some(ja),vec![],json!({"type":"journal","fact":"journal_first.observed"}));
    p.rpc("journal_wrapper","GetAgentLocationWrap",Some(ja),vec![],wrapper("journal_first.observed"));
    p.exact("journal_system","GetSolarSystemOfAgent",None,vec![Value::Int(ja)],Value::Int(journal.system));
    p.exact("journal_homebase","WarpToLocation",Some(ja),homebase_args(),Value::None);
    p.document["relations"]=json!([
        {"op":"eq","paths":["first.observed","repeat.observed","concurrent_a.observed","cold.observed"]},
        {"op":"ne","paths":["first.observed.item_id","concurrent_b.observed.item_id"]},
        {"op":"ne","paths":["first.observed.pos","concurrent_b.observed.pos"]},
        {"op":"eq","paths":["scene.observed.anchor_a","scene.observed.anchor_b"]},
        {"op":"distance_le","paths":["scene.observed.reconstructed_anchor_a","scene.observed.reconstructed_anchor_b"],"meters":0.01},
        {"op":"finite_point","paths":["journal_first.observed.pos"]},
        {"op":"outside","paths":["journal_first.observed.pos","journal_first.observed.anchor_pos","journal_first.observed.anchor_radius"]}
    ]);
    p
}
pub(super) fn guards(rig:&Rig)->Plan {
    use infinity_core::messages::missions as text;
    let mut p=Plan::new();let (a,station)=(rig.agents[0],station(rig));
    p.agent("agent",rig,a);
    p.document["system_security"]=json!(rig.sde.map.system(rig.system).unwrap().security.unwrap());
    for (id,bound,text) in [("unbound",None,text::SPACE_AGENT_BOUND),("unknown",Some(i64::MAX),text::AGENT_REQUIRED),
        ("station",Some(station),text::SPACE_AGENT_REQUIRED),("docked",Some(a),text::SPACE_AGENT_PILOT),
        ("missing_ship",Some(a),text::SPACE_AGENT_PILOT),("cross_system",Some(a),text::SPACE_AGENT_SYSTEM),
        ("scrambled",Some(a),infinity_core::messages::effects::WARP_SCRAMBLED)] {
        p.refusal(id,"WarpToAgentInSpace",bound,vec![],text);
    }
    let s=rig.sde.map.station(agent(station).unwrap().station_id).unwrap();
    p.exact("station_wrapper","GetAgentLocationWrap",Some(station),vec![],Value::dict([
        ("locationID",Value::Int(s.station_id)),("locationType",Value::str("station")),
        ("solarsystemID",Value::Int(s.solar_system_id.unwrap())),("typeID",Value::Int(s.type_id.unwrap()))]));
    p.state("cleanup_keys");p
}
pub(super) fn invalid_career(ids:[i64;3])->[Vec<Value>;7] {
    [vec![],vec![Value::Int(ids[0])],vec![Value::List(vec![Value::Bool(true)])],
        vec![Value::List(vec![Value::Float(ids[0] as f64)])],vec![Value::List(vec![Value::Int(0)])],
        vec![Value::List(vec![Value::Int(-1)])],vec![Value::list([]),Value::Int(1)]]
}
pub(super) fn career_sequences(ids:[i64;3])->[(&'static str,Value);2] {
    [("valid",Value::List(ids.map(Value::Int).to_vec())),
        ("duplicate",Value::Tuple(vec![Value::Int(ids[0]),Value::Int(ids[0]),Value::Int(ids[1]),Value::Int(ids[2])]))]
}
pub(super) fn career(rig:&Rig)->Plan {
    let mut p=Plan::new();let ids=[rig.agents[0],rig.agents[1],i64::MAX];
    for (id,sequence) in career_sequences(ids) {
        p.exact(id,"GetCompletedCareerAgentIDs",None,vec![sequence],Value::Dict(ids.map(|id|(Value::Int(id),Value::Bool(false))).to_vec()));
    }
    for (i,args) in invalid_career(ids).into_iter().enumerate() {
        p.refusal(&format!("invalid_{i}"),"GetCompletedCareerAgentIDs",None,args,infinity_core::messages::missions::CAREER_AGENT_ARGUMENTS);
    }
    p.refusal("unauthenticated","GetCompletedCareerAgentIDs",None,vec![Value::List(ids.map(Value::Int).to_vec())],infinity_core::messages::missions::CHARACTER_REQUIRED);
    p.state("cleanup_keys");p
}
