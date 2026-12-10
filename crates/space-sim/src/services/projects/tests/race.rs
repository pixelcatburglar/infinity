//! Real source COMMIT in the terminal prepare/admission gap. The barrier only
//! schedules existing gameplay; all custody, journal, receipt and payout work
//! is performed by production mining and terminal transactions.
use super::*;
use super::{gameplay::Mining,source_capture::MiningLedgerInput};
use marshal::Value as M;
use infinity_core::consts::{FLAG_CARGO,IX_LOCATION_ID};
pub(super) const GOAL:[u8;16]=[0xe1;16];
pub(super) const ASSET:[u8;16]=[0xe2;16];
const SYMBOL:&str="terminal-ledger-gap";
pub(super) struct Race{mining:Mining,group:i64,category:i64,source:MiningLedgerInput,create:Option<Operation>,close:Operation,claim:Operation}
impl Race{
    pub(super) async fn prepare(scene:&Scene,close_at:i64)->Self{
        let mining=Mining::new(scene,1).await;let hull=mining.hull;
        let sde=scene.gateway.world.sde();let kind=sde.types.get(mining.ore).unwrap();let group=i64::from(kind.group_id.unwrap());let category=i64::from(kind.category_id.unwrap());
        let source=MiningLedgerInput::snapshot(&scene.db,SYMBOL,json!({"character_id":hull.actor,"solar_system_id":hull.system,"type_id":mining.ore,"corporation_id":scene.corporation,"source_ship_id":hull.ship,"source_ship_type_id":hull.kind,"resource_kind":"ore"}),16).await;
        let created=infinity_core::time::filetime_from_unix_ms(1_577_836_800_000);
        let name=format!("terminal-ledger-gap-{}",scene.actor(0));
        let mut create=lifecycle::create(scene,"gap-create",&name,&GOAL,&ASSET,10,true,created,"2020-01-01T00:00:00");
        nested(&mut create.request,"contribution_configuration",|config|nested(config,"mined_ore",producers::unrestricted));
        let attributes=attributes(&create.request,scene.actor(0),scene.corporation,created,0,1,None,&ASSET);
        put(&mut create.notices[0].message,"goal",P::Message(attributes));
        let formatted=&mut create.notices[0].client[1];formatted["method_id"]=json!({"hex":hex(b"MineOre")});formatted["contribution_fields"]=json!({"solar_system":null,"ore":null});
        create.client["kwargs"]["method_id"]=json!("MineOre");create.client["kwargs"]["contribution_fields"]=json!({"solar_system":null,"ore":null});
        let request=goal_request("Close",&GOAL);
        let mut close=lifecycle::ok("gap-close",request.clone(),0,close_at,response(&request),lifecycle::client("close_goal",json!({"goal_id":lifecycle::uuid(&GOAL)}),Value::Null));
        let mut contributed=lifecycle::notice("gap.contributed","Contributed",&GOAL,hull.actor,vec![hull.actor],json!([lifecycle::uuid(&GOAL),2,2]));
        sequential(&mut contributed.message,"contributor",hull.actor);put(&mut contributed.message,"previous_progress",P::U64(0));put(&mut contributed.message,"current_progress",P::U64(2));timestamp(&mut contributed.message,"timestamp",0);
        let mut progressed=lifecycle::notice("gap.progressed","Progressed",&GOAL,hull.actor,lifecycle::public(scene),json!([lifecycle::uuid(&GOAL),2]));put(&mut progressed.message,"current_progress",P::U64(2));
        let mut closed=lifecycle::notice("gap.closed","Closed",&GOAL,scene.actor(0),lifecycle::public(scene),json!([lifecycle::uuid(&GOAL)]));sequential(&mut closed.message,"closer",scene.actor(0));
        close.notices=vec![contributed,progressed,closed];
        let mut claim=lifecycle::redeem(scene,"gap-claim",&GOAL,2,close_at);claim.pilot=1;for notice in &mut claim.notices{notice.actor=hull.actor;notice.recipients=vec![hull.actor];}
        Self{mining,group,category,source,create:Some(create),close,claim}
    }
    pub(super) fn take_create(&mut self)->Operation{self.create.take().unwrap()}
    pub(super) fn records(&self,scene:&Scene)->Vec<Value>{
        let mut rows=self.close.records(scene);rows.extend(self.claim.records(scene));
        let row=rows.iter_mut().find(|row|row["id"]=="gap.contributed").unwrap();
        row["value"]["fields"]["timestamp"]=json!({"$source_timestamp":SYMBOL});row["source_input"]=self.source.template();
        let item=json!({"header":["itemID","typeID","ownerID","locationID","flagID","quantity","groupID","categoryID","customInfo"],"rows":[[{"$allocated":"gap.ore-item"},self.mining.ore,self.mining.hull.actor,self.mining.hull.ship,FLAG_CARGO,2,self.group,self.category,null]]});
        let change=Value::Object([(IX_LOCATION_ID.to_string(),json!(0))].into_iter().collect());
        rows.push(expected("gap.ore-item-change","marshal_notice","OnItemChange","preaction two-unit physical mining cargo allocation and SDE row",self.mining.hull.actor,&[self.mining.hull.actor],json!([item,change,null]),json!({})));rows
    }
    pub(super) async fn run(mut self,scene:&mut Scene,capture:&mut Capture,ids:&mut BTreeMap<Vec<u8>,Vec<u8>>){
        drain_ancillary(scene,capture,0);
        let id=super::super::model::id_text(ids[GOAL.as_slice()].as_slice().try_into().unwrap());
        let before=infinity_economy::wallets::balance(&scene.db,self.mining.hull.actor).await.unwrap();
        let mut barrier=scheduling::Barrier::install(&id);
        let mut request=self.close.request.clone();replace_ids(&mut request,ids);
        let pilot=&scene.pilots[0];let actor=pilot.ids.character;
        capture.request("gap-close.request",actor,&request);
        let reply={
            let close=crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&request,pilot.ids.account,actor,pilot.application,self.close.at);
            let delivery=async{
                barrier.reached().await;
                self.source.begin(capture);let log=self.mining.commit(2).await;assert_eq!(log.quantity,2);self.source.committed(capture);
                self.source.observe(&scene.db,capture).await;
                timestamp(&mut self.close.notices[0].message,"timestamp",self.source.occurred_at());
                self.source.consumer_begin(capture);barrier.resume();
            };
            let(reply,())=tokio::join!(close,delivery);reply
        };
        capture.response("gap-close.response",actor,&request,&reply);assert_eq!((reply.status_code,reply.status_message.as_str()),(200,""));
        let expected=self.close.response.as_ref().unwrap();let actual=reply.payload.as_ref().unwrap();assert_eq!(DynamicMessage::decode(expected.descriptor(),actual.value.as_slice()).unwrap(),*expected);
        drain(scene,capture,&self.close.notices,ids);
        let owner=self.mining.hull.actor;let ship=self.mining.hull.ship;let flag=FLAG_CARGO;let ore=self.mining.ore;
        let rows=scene.db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND location_id=$2 AND flag_id=$3 AND type_id=$4 AND quantity=2 AND NOT singleton ORDER BY item_id LIMIT 2",&[&owner,&ship,&flag,&ore]).await.unwrap();assert_eq!(rows.len(),1);let item=rows[0].get::<_,i64>("item_id");
        capture.resolve("gap.ore-item","item_id",json!(item),"bounded independent physical mining cargo lookup",json!({"owner_id":owner,"location_id":ship,"flag_id":flag,"type_id":ore,"quantity":2}),2,vec![json!({"value":item})]);
        let row=infinity_service::values::item_descriptor().row(&[M::Int(item),M::Int(i64::from(ore)),M::Int(owner),M::Int(ship),M::Int(i64::from(flag)),M::Int(2),M::Int(self.group),M::Int(self.category),M::None]);
        let expected_item=M::tuple([row,M::Dict(vec![(M::Int(IX_LOCATION_ID),M::Int(0))]),M::None]);let mut item_count=0;
        for pilot in &mut scene.pilots{while let Ok((event,args))=pilot.notifications.try_recv(){if event=="OnItemChange"{assert_eq!(pilot.ids.character,owner);let actual=M::Tuple(args);assert_eq!(actual,expected_item);item_count+=1;capture.marshal("gap.ore-item-change","marshal_notice","OnItemChange",owner,&[owner],&actual);}else{capture.ancillary(owner,pilot.ids.character,&event,args);}}}assert_eq!(item_count,1);
        self.source.consumer_dispatched(&scene.db,capture).await;
        let project=infinity_storage::dao::projects::instances::get(&scene.db,&id).await.unwrap().unwrap();assert_eq!((project.status.as_str(),project.progress),("closed",2));
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,&id).await.unwrap();assert_eq!(pools.len(),1);
        use infinity_core::isk::IskAmount;
        assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].paid,pools[0].refunded),(IskAmount::from_cents(15).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::ZERO,IskAmount::from_cents(12).unwrap()));
        send(scene,capture,&self.claim,ids).await;
        assert_eq!(infinity_economy::wallets::balance(&scene.db,self.mining.hull.actor).await.unwrap(),before.checked_add(IskAmount::from_cents(3).unwrap()).unwrap());
        let right=infinity_storage::dao::projects::participants::entitlements(&scene.db,&id,self.mining.hull.actor).await.unwrap();assert_eq!(right.len(),1);assert_eq!(right[0].earned,right[0].paid);assert_eq!(right[0].earned,IskAmount::from_cents(3).unwrap());
        self.mining.cleanup().await;
    }
}
