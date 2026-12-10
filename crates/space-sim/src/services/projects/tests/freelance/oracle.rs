//! Independent descriptor-authored project snapshots from fixture inputs.
//! This module never calls production response encoders or reads returned values.
use super::*;

pub(super) struct Project {
    pub id: [u8;16], pub name: String, pub configuration: DynamicMessage,
    pub created: i64, pub deadline: i64, pub target: u64, pub max_participants: u32,
    pub minimum_age: Option<u64>, pub acl: Option<i64>, pub broadcast: Vec<i64>,
    pub base_fee: i64, pub broadcasting_fee: i64,
}
impl Project {
    pub fn draft(&self) -> DynamicMessage {
        let mut draft=project_request("Create",None);
        put(&mut draft,"name",P::String(self.name.clone()));
        put(&mut draft,"description",P::String("Freelance player flow".into()));
        put(&mut draft,"target_progress",P::U64(self.target));
        put(&mut draft,"career",P::EnumNumber(4));
        timestamp(&mut draft,"deadline",self.deadline);
        put(&mut draft,"configuration",P::Message(self.configuration.clone()));
        nested(&mut draft,"contribution_modifiers",|value|{
            put(value,"contributions_per_participant_unlimited",P::Bool(true));
            put(value,"progress_per_contribution_unlimited",P::Bool(true));
            put(value,"default_multiplier",P::Bool(true));
        });
        nested(&mut draft,"participation_restrictions",|value|{
            put(value,"max_committed_participants",P::U32(self.max_participants));
            nested(value,"age_restriction",|age|{
                put(age,"no_max_age",P::Bool(true));
                if let Some(minimum)=self.minimum_age{put(age,"min_age",P::U64(minimum));}
                else{put(age,"no_min_age",P::Bool(true));}
            });
        });
        nested(&mut draft,"broadcast_locations",|locations|{
            let systems=self.broadcast.iter().map(|system|{
                let mut id=named("eve_public.solarsystem.Identifier");
                put(&mut id,"sequential",P::U64((*system).try_into().unwrap()));P::Message(id)
            }).collect();put(locations,"solar_systems",P::List(systems));
        });
        nested(&mut draft,"reward",|value|nested(value,"payout_per_unit",|amount|currency(amount,0,15_000_000)));
        nested(&mut draft,"expected_cost",|value|{
            nested(value,"base_fee",|amount|currency(amount,self.base_fee,0));
            nested(value,"broadcasting_fee",|amount|currency(amount,self.broadcasting_fee,0));
            let nanos=i64::try_from(self.target).unwrap()*15_000_000;
            nested(value,"reward_deposit",|amount|currency(amount,nanos/1_000_000_000,(nanos%1_000_000_000).try_into().unwrap()));
            nested(value,"total_cost",|amount|currency(amount,self.base_fee+self.broadcasting_fee+nanos/1_000_000_000,(nanos%1_000_000_000).try_into().unwrap()));
        });
        if let Some(acl)=self.acl{sequential(&mut draft,"acl",acl);}else{put(&mut draft,"no_acl",P::Bool(true));}
        draft
    }
    pub fn attributes(&self,scene:&Scene,state:i32,progress:u64,committed:u32,total:u32,contributors:u32,finished:Option<i64>)->DynamicMessage{
        let draft=self.draft();let mut value=named("eve_public.freelance.project.Attributes");
        sequential(&mut value,"owner",scene.corporation);sequential(&mut value,"creator",scene.actor(0));
        put(&mut value,"state",P::EnumNumber(state));timestamp(&mut value,"created",self.created);
        for field in ["name","description","career","deadline","target_progress","configuration","contribution_modifiers","participation_restrictions","broadcast_locations","reward"]{
            put(&mut value,field,draft.get_field_by_name(field).unwrap().into_owned());
        }
        put(&mut value,"current_progress",P::U64(progress));put(&mut value,"committed_participants",P::U32(committed));
        put(&mut value,"total_participants",P::U32(total));put(&mut value,"total_contributors",P::U32(contributors));
        if let Some(at)=finished{timestamp(&mut value,"finish_time",at);}else{put(&mut value,"not_finished",P::Bool(true));}value
    }
    pub fn display(&self,scene:&Scene,state:i32,progress:u64,committed:u32,total:u32,contributors:u32,participation:i32,personal:u64,unredeemed:u64,finished:Option<i64>)->Value{
        json!({"project_id":uuid(&self.id),"owner_id":scene.corporation,"creator_id":scene.actor(0),"state":state,
            "name":self.name,"description":"Freelance player flow","career_path":7,"target_progress":self.target,
            "current_progress":progress,"isk_per_unit":float(15_000_000_f64*1e-9_f64),"created_time":{"$filetime":self.created},
            "expiration_time":{"$filetime":self.deadline},"finish_time":finished.map(|at|json!({"$filetime":at})),
            "broadcast_location_ids":{"$set":self.broadcast},"participants_count":committed,"total_participants":total,"total_contributors":contributors,
            "contribution_method_configuration":{"protobuf":"eve_public.freelance.contributionmethod.Configuration","value":projection(&self.configuration)},
            "contribution_limit":null,"contribution_multiplier":1,"individual_contribution_limit":null,
            "age_restriction":{"max":null,"min":self.minimum_age},"max_committed_participants":self.max_participants,
            "contribution":personal,"unclaimed_rewards":unredeemed,"participation_state":participation})
    }
    pub fn create(&self,scene:&Scene,id:&str)->Operation{
        let request=self.draft();let mut payload=response(&request);
        nested(&mut payload,"created",|value|identifier(value,"project",&self.id));
        let deposit=self.target as f64*0.015;
        let kwargs=json!({"project_draft":{"$draft":{"name":self.name,"description":"Freelance player flow","career_path":7,
            "target_progress":self.target,"contribution_method_configuration":{"$configuration_hex":hex(&self.configuration.encode_to_vec())},
            "end_time":self.deadline,"broadcast_locations":self.broadcast,"payout_per_unit":0.015,
            "expected_cost":{"$creation_cost":{"base_fee":self.base_fee,"broadcasting_fee":self.broadcasting_fee,"reward_deposit":deposit,"total_cost":self.base_fee as f64+self.broadcasting_fee as f64+deposit}},
            "max_committed_participants":self.max_participants,"min_character_age":self.minimum_age,"access_list":self.acl}}});
        let mut operation=ok(id,request,0,self.created,payload,client("create",kwargs,uuid(&self.id)));
        operation.allocation=Some((self.id,[0;16],false));
        let mut created=notice(scene,&format!("{id}.created"),"Created",&self.id,0,vec![scene.actor(0)],json!([uuid(&self.id)]));
        put(&mut created.message,"attributes",P::Message(self.attributes(scene,1,0,0,0,0,None)));
        nested(&mut created.message,"admin_project_details",|admin|if let Some(acl)=self.acl{sequential(admin,"acl",acl);}else{put(admin,"no_acl",P::Bool(true));});
        operation.notices.push(created);operation
    }
    pub fn get(&self,scene:&Scene,id:&str,pilot:usize,manager:bool,state:i32,progress:u64,committed:u32,total:u32,contributors:u32,participation:i32,personal:u64,unredeemed:u64,finished:Option<i64>)->Operation{
        let request=project_request(if manager{"GetForManager"}else{"Get"},Some(&self.id));let mut payload=response(&request);
        put(&mut payload,"project",P::Message(self.attributes(scene,state,progress,committed,total,contributors,finished)));
        put(&mut payload,"state",P::EnumNumber(participation));put(&mut payload,"progress",P::U64(personal));put(&mut payload,"units_unredeemed",P::U64(unredeemed));
        let mut display=self.display(scene,state,progress,committed,total,contributors,participation,personal,unredeemed,finished);
        if manager{nested(&mut payload,"admin_project_details",|admin|if let Some(acl)=self.acl{sequential(admin,"acl",acl);}else{put(admin,"no_acl",P::Bool(true));});display["access_list"]=json!(self.acl);}
        ok(id,request,pilot,self.created,payload,client(if manager{"get_managed_project"}else{"get_project"},json!({"project_id":uuid(&self.id)}),display))
    }
}
