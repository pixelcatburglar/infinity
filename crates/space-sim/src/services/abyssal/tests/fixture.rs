//! Real SDE, Lua content host and lawful fitted player vessels for Abyss flows.
//! Initial inventory is fixture input; normal startup evacuates stale runs except
//! during restart-state verification. Subsequent movement, shots and loot use owners.
use std::sync::Arc;
use crate::{client::Client, db::Db, space::World};
use crate::services::tests::{self as shared, fixture};
use crate::lua::content::abyssal::model::CompiledAbyssContent;
use infinity_core::{consts::*, session::OnlineSession};
use infinity_storage::dao::items;
use infinity_service::call::{Call,CallError};
use marshal::Value;

#[path="sustain.rs"]
pub(super) mod sustain;

pub(super) struct Scene {
    pub db: Db,
    pub world: Arc<World>,
    pub sde: Arc<infinity_sde::Sde>,
    pub content: Arc<CompiledAbyssContent>,
    pub origin: i64,
    pub home: i64,
}

pub(super) struct Pilot {
    pub client: Client,
    pub owner: fixture::ShipFixture,
    pub loadout: Option<fixture::combat::Loadout>,
    pub key: i64,
    pub implant: i64,
    pub cargo_fill: Option<(i64,i64)>,
    pub mode: i64,
    pub run: Option<i64>,
    pub _peer: tokio::net::TcpStream,
}

impl Scene {
    pub async fn new() -> Self {
        crate::tests::init_config();
        let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde=crate::tests::shared_sde(&db).await;
        let world=World::new(db.clone(),sde.clone(),1);
        let mut cfg=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        cfg.lua.enabled=true;
        cfg.lua.call_budget_ms=cfg.lua.call_budget_ms.max(10_000);
        fixture::start_content_host(&cfg,&db,&sde,&world).await;
        if std::env::var("ABYSSAL_PROCESS_STAGE").as_deref()!=Ok("restart") {
            super::super::evacuation::startup(&db,&world).await.unwrap();
        }
        let pin=crate::lua::content_policy("abyssal").unwrap();
        let content=pin.abyssal().expect("real authored startup Abyss content").clone();
        let station=sde.map.stations().find(|station|station.solar_system_id.is_some_and(|system|
            sde.map.system(system).is_some_and(|s|s.security.unwrap_or(0.0)>=0.8))
            && station.constellation_id.is_some() && station.region_id.is_some()).expect("real high security medical station");
        let origin=station.solar_system_id.unwrap();
        let home=station.station_id;
        Self {db,world,sde,content,origin,home}
    }

    pub async fn pilot(&self, mode: i64, armed: bool) -> Pilot {
        self.prepare_pilot(mode,armed,true).await
    }

    pub async fn fleet_member(&self, mode: i64) -> Pilot {
        self.prepare_pilot(mode,true,false).await
    }

    async fn prepare_pilot(&self, mode: i64, armed: bool, create_fleet: bool) -> Pilot {
        Box::pin(async move {
        let hull=fixture::combat::named(&self.sde,match (mode,armed) {
            (1,true)=>"Cerberus",(2,true)=>"Hawk",(3,true)=>"Flycatcher",
            (1,false)=>"Caracal Navy Issue",(2,false)=>"Merlin",(3,false)=>"Cormorant",_=>panic!("ordinary mode")});
        assert!(self.content.hulls[&mode].contains(&hull),"real SDE approved hull membership");
        let filament=self.content.filament(0,self.content.definitions.environment.weather_ids[0]).expect("real T0 filament");
        let keys=self.content.definitions.modes.iter().find(|m|m.id==mode).unwrap().keys;
        let implant=self.sde.types.iter().find(|t|t.published==Some(true) && t.category_id==Some(CATEGORY_IMPLANT)
            && t.group_id!=Some(GROUP_BOOSTER)).expect("real active body implant").type_id;
        let mut owner=fixture::create_ship(&self.db,hull,fixture::ShipLocation::Space {system:self.origin},&[
            fixture::ShipItemSpec {type_id:filament,flag_id:FLAG_CARGO,quantity:keys,singleton:false,online:false,attributes:&[]}
        ]).await.unwrap();
        let key=owner.items[0];
        let character=owner.character;
        let ship=owner.ship;
        self.db.execute("UPDATE game.characters SET home_station_id=$2 WHERE character_id=$1",&[&character,&self.home]).await.unwrap();
        let implant=items::transfers::insert(&self.db,implant,character,character,FLAG_IMPLANT,1).await.unwrap();
        self.db.execute("UPDATE game.items SET singleton=true,brain_slot=1 WHERE item_id=$1",&[&implant]).await.unwrap();
        owner.items.push(implant);
        let loadout=if armed {
            Some(self.db.transaction(|tx,_:&mut()| {let sde=self.sde.clone();Box::pin(async move {
                sustain::equip(tx,&sde,character,ship,mode).await
            })},|value,()|async move {Ok::<_,CallError>(value)}).await.unwrap())
        }else{None};
        if armed {
            let ammo=fixture::combat::named(&self.sde,if mode==1 {"Caldari Navy Scourge Heavy Assault Missile"}else{"Caldari Navy Scourge Light Missile"});
            let volume=self.sde.types.get(ammo).unwrap().volume.expect("real ammunition volume");
            let fit=crate::services::fit::Fit::load(&self.db,self.sde.clone(),character,ship).await.unwrap();
            let capacity=fit.dogma.value(infinity_dogma::Key::Ship,dogma::ATTR_CAPACITY);
            assert!(volume.is_finite()&&volume>0.0&&capacity.is_finite()&&capacity>0.0);
            let cargo=items::loading::load_items(&self.db,items::loading::ItemQuery::Location(ship)).await.unwrap();
            let stocked:i64=cargo.iter().filter(|i|i.flag_id==FLAG_CARGO&&i.type_id==ammo).map(|i|i.quantity).sum();
            let limit=(capacity*0.5/volume).floor() as i64;
            assert!(limit>0&&stocked<=limit,"initial ammunition stays within half the real cargo hold");
            let amount=limit-stocked;
            let used:f64=cargo.iter().filter(|i|i.flag_id==FLAG_CARGO).map(|i|self.sde.types.get(i.type_id).unwrap().volume.unwrap()*i.quantity as f64).sum();
            assert!(used+amount as f64*volume<=capacity,"finite initial ammunition and existing cargo fit together");
            if amount>0 {
                if let Some(stack)=cargo.iter().find(|i|i.flag_id==FLAG_CARGO&&i.type_id==ammo&&!i.singleton) {
                    assert_eq!(self.db.execute("UPDATE game.items SET quantity=$2 WHERE item_id=$1",&[&stack.item_id,&limit]).await.unwrap(),1);
                }else{items::transfers::insert(&self.db,ammo,character,ship,FLAG_CARGO,limit).await.unwrap();}
            }
        }
        let cargo_fill=if mode==1 && armed {
            let expander_type=fixture::combat::named(&self.sde,"Expanded Cargohold II");
            let expander=fixture::combat::equip_type(&self.db,&self.sde,character,ship,None,expander_type,&[]).await.unwrap();
            let fit=crate::services::fit::Fit::load(&self.db,self.sde.clone(),character,ship).await.unwrap();
            let capacity=fit.dogma.value(infinity_dogma::Key::Ship,dogma::ATTR_CAPACITY);
            let cargo=items::loading::load_items(&self.db,items::loading::ItemQuery::Location(ship)).await.unwrap();
            let used:f64=cargo.iter().filter(|i|i.flag_id==FLAG_CARGO).map(|i|
                self.sde.types.get(i.type_id).unwrap().volume.unwrap()*i.quantity as f64).sum();
            let material=fixture::combat::named(&self.sde,"Tritanium");
            let volume=self.sde.types.get(material).unwrap().volume.unwrap();
            let amount=((capacity-used)/volume).floor() as i64;
            assert!(amount>0);
            let filler=items::transfers::insert(&self.db,material,character,ship,FLAG_CARGO,amount).await.unwrap();
            Some((expander,filler))
        }else{None};
        owner.items.extend(items::loading::load_items(&self.db,items::loading::ItemQuery::Location(ship)).await.unwrap()
            .into_iter().map(|i|i.item_id).filter(|id|*id!=key));
        self.world.system(self.origin).await.unwrap();
        let position=[1.0e10+(ship%1_000) as f64*1.0e7,1.0e10,1.0e10];
        let free=items::space_ships::FreeShip {item_id:ship,type_id:hull,owner_id:character,corporation_id:1,alliance_id:-1,pos:position};
        let prepared=crate::services::ship::balls::piloted(&self.db,self.sde.clone(),&free,character,0.0).await.unwrap();
        self.world.with(self.origin,move |s|prepared.install(s,|s,b|s.add_ship(b))).await.unwrap();
        fixture::bind_cold(&self.world,self.origin,hull,&[(character,ship)]).await;
        let (mut client,peer)=shared::client_with_sde(self.db.clone(),character,self.sde.clone()).await;
        client.world=self.world.clone();
        client.login.user_id=owner.account;
        client.login.session_id=owner.account;
        client.session.apply(vec![("userid",Value::Int(owner.account)),("charid",Value::Int(character)),
            ("shipid",Value::Int(ship)),("corpid",Value::Int(1)),("role",Value::Int(ROLE_PLAYER_LOGIN)),
            ("solarsystemid",Value::Int(self.origin)),("solarsystemid2",Value::Int(self.origin)),("stationid",Value::None)]);
        self.world.register_pilot(character,client.notify_tx.clone());
        self.world.set_online_session(character,OnlineSession::from_session(&client.session));
        crate::services::crimewatch::safety::prime(&self.db,character).await.unwrap();
        if mode!=1 && create_fleet {
            crate::services::dispatch(&mut client,&Call {request:None,service:"fleetObjectHandler",method:"CreateFleet",
                args:&[],kwargs:&Value::None,bound:false,bind_params:None}).await.unwrap();
            let fleet=client.bound.values().find_map(|(service,value)|
                (service=="fleetObjectHandler").then(||value.as_int()).flatten()).unwrap();
            crate::services::dispatch(&mut client,&Call {request:None,service:"fleetObjectHandler",method:"Init",
                args:&[],kwargs:&Value::None,bound:true,bind_params:Some(&Value::Int(fleet))}).await.unwrap();
            assert_eq!(crate::services::fleets::loot_fleet(character),Some(fleet),"co-op admission requires a real initialized fleet");
        }
        // The real registration arms SESSIONCHANGEDELAY; wait rather than bypass it.
        tokio::time::timeout(std::time::Duration::from_secs(30),async {
            while !self.world.ship_change_ready(character,client.session.sid,infinity_core::time::filetime_now()) {
                assert!(self.world.after(self.origin,100).await);
            }
        }).await.expect("registered pilot becomes ready before its first player action");
        Pilot {client,owner,loadout,key,implant,cargo_fill,mode,run:None,_peer:peer}
        }).await
    }

    pub async fn cleanup(self, pilots: Vec<Pilot>) {
        super::super::evacuation::shutdown(&self.db,&self.world).await.unwrap();
        for mut pilot in pilots {
            if let Some(fleet)=crate::services::fleets::loot_fleet(pilot.owner.character) {
                crate::services::dispatch(&mut pilot.client,&Call {request:None,service:"fleetObjectHandler",method:"LeaveFleet",
                    args:&[],kwargs:&Value::None,bound:true,bind_params:Some(&Value::Int(fleet))}).await.unwrap();
            }
            if let Some(run)=pilot.run {
                for table in ["abyssal_leases","abyssal_objects","abyssal_members","abyssal_rooms","abyssal_runs"] {
                    self.db.execute(&format!("DELETE FROM game.{table} WHERE run_id=$1"),&[&run]).await.unwrap();
                }
            }
            fixture::cleanup_ship(&self.db,Some(&self.world),pilot.owner).await.unwrap();
        }
    }

    pub async fn invite(&self, leader: &mut Pilot, member: &mut Pilot) {
        let fleet=crate::services::fleets::loot_fleet(leader.owner.character).unwrap();
        fleet_call(leader,fleet,"Invite",&[Value::Int(member.owner.character),Value::None,Value::None,Value::None]).await;
        let hull=items::inventory::type_id(&self.db,member.owner.ship).await.unwrap().unwrap();
        fleet_call(member,fleet,"AcceptInvite",&[Value::Int(i64::from(hull))]).await;
        assert_eq!(crate::services::fleets::loot_fleet(member.owner.character),Some(fleet));
        assert_eq!(member.client.session.int("fleetid"),Some(fleet));
    }
}

pub(super) async fn fleet_call(pilot: &mut Pilot, fleet: i64, method: &'static str, args: &[Value]) {
    assert_eq!(crate::services::dispatch(&mut pilot.client,&Call {request:None,service:"fleetObjectHandler",method,
        args,kwargs:&Value::None,bound:true,bind_params:Some(&Value::Int(fleet))}).await.unwrap(),Value::None);
}

pub(super) async fn approach(client: &mut Client, object: i64) {
    let system=client.session.int("solarsystemid").unwrap();
    let ship=client.session.int("shipid").unwrap();
    let ball=client.world.ball(system,object).await.expect("real target ball");
    let source=client.world.ball(system,ship).await.unwrap();
    let position=[ball.pos[0]+f64::from(ball.radius)+f64::from(source.radius)+500.0,ball.pos[1],ball.pos[2]];
    client.world.with(system,move |s|s.command(ship,move |ball,_,_|{ball.pos=position;ball.vel=[0.0;3];Vec::new()})).await.unwrap();
    assert!(client.world.after(system,1_000).await);
}
