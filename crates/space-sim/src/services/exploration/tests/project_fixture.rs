//! Initial legal ship/site/probe state for actual RequestScans project consumers.
//! The fixture never marks a signature resolved. Only the production scan RPC's
//! actor-timed completion can create authorization and its durable natural source.
use super::*;
use crate::services::tests::fixture::scanning as inputs;
use infinity_storage::dao::items;

pub(in crate::services) struct PreparedScan{
    pub(in crate::services) site:i64,
    pub(in crate::services) ship:i64,
    pub(in crate::services) actor:i64,
    pub(in crate::services) system:i64,
    pub(in crate::services) request:Value,
    probes:Vec<i64>,modules:Vec<i64>,
}
pub(in crate::services) async fn prepare(client:&mut Client)->PreparedScan{
    let actor=client.session.int("charid").unwrap();
    let system=client.session.int("solarsystemid2").unwrap();
    assert!(client.world.with(system,move|system|system.pilot_ball(actor).is_some()).await!=Some(true),
        "scan fixture must be prepared before this pilot enters its authored initial hull");
    inputs::train(&client.db,&client.sde,actor).await;
    let ship=items::creation::positioned(&client.db,inputs::HULL,actor,system,[0.0;3]).await.unwrap();
    items::ship_assembly::begin_new(&client.db,&[ship]).await.unwrap();
    let mut modules=Vec::new();
    for(kind,flag,online)in inputs::modules(true){
        let module=items::creation::rookie_ship(&client.db,kind,actor,ship,flag).await.unwrap();
        client.db.execute("UPDATE game.items SET online=$2 WHERE item_id=$1",&[&module,&online]).await.unwrap();
        modules.push(module);
    }
    // Existing SDE duration is a fixture input, not a changed actor clock or a
    // completion hook. The real scan still schedules and executes its own work.
    items::dogma::set_override(&client.db,modules[0],infinity_core::consts::dogma::ATTR_DURATION,1.0).await.unwrap();
    infinity_storage::dao::characters::selection::set_ship(&client.db,actor,ship).await.unwrap();
    client.db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2 WHERE character_id=$1",&[&actor,&system]).await.unwrap();
    client.session.apply(vec![("shipid",Value::Int(ship)),("stationid",Value::None),("solarsystemid",Value::Int(system))]);
    client.world.set_online_session(actor,infinity_core::session::OnlineSession::from_session(&client.session));
    let corporation=client.session.int("corpid").unwrap();
    let row=items::space_ships::FreeShip{item_id:ship,type_id:inputs::HULL,owner_id:actor,corporation_id:corporation,alliance_id:-1,pos:[0.0;3]};
    let prepared=crate::services::ship::balls::piloted(&client.db,client.sde.clone(),&row,actor,0.0).await.unwrap();
    client.world.system(system).await.unwrap();
    client.world.with(system,move|system|prepared.install(system,|system,ball|system.add_ship(ball))).await.unwrap();
    ensure_loaded(&client.db,&client.world,system).await.unwrap();
    let site=infinity_storage::dao::exploration::reserve_site_ids(&client.db,1).await.unwrap()[0];
    let mut taken=state().sites.values().map(|site|site.target.clone()).collect();
    let signature=new_site(site,system,[0.0;3],Kind::Signature,STRENGTH_ALL,2.0,&mut taken);
    save_site(&client.db,&signature).await.unwrap();
    let mut probes=Vec::new();let mut request=Vec::new();
    {
        let mut state=state();state.loaded.insert(system);state.sites.insert(site,signature);
        let lifetime_ms=client.sde.types.attribute(inputs::PROBE,ATTR_EXPLOSION_DELAY).unwrap_or(3_600_000.0);
        let expiry=filetime_now()+(lifetime_ms*10_000.0) as i64;
        for _ in 0..4{
            let id=crate::space::probe_ids::next_probe_id();
            state.probes.insert(id,Probe{char_id:actor,system,type_id:inputs::PROBE,binding_owner:None,pos:[0.0;3],expiry,bonuses:ProbeBonuses::default()});
            probes.push(id);request.push((Value::Int(id),keyval([("destination",pos_value([0.0;3])),("scanRange",Value::Float(AU))])));
        }
    }
    PreparedScan{site,ship,actor,system,request:Value::Dict(request),probes,modules}
}
impl PreparedScan{
    pub(in crate::services) async fn cleanup(self,client:&Client){
        {let mut state=state();state.sites.remove(&self.site);for id in self.probes{state.probes.remove(&id);}state.reported.remove(&(self.actor,self.system));}
        client.world.remove_ball(self.system,self.ship).await;crate::services::combat::forget_ship(self.ship);
        client.world.flush_positions().await.unwrap();
        client.db.execute("DELETE FROM game.exploration_scanned WHERE site_id=$1 AND character_id=$2",&[&self.site,&self.actor]).await.unwrap();
        client.db.execute("DELETE FROM game.exploration_sites WHERE site_id=$1",&[&self.site]).await.unwrap();
        let mut ids=self.modules;ids.push(self.ship);
        client.db.execute("DELETE FROM game.item_attributes WHERE item_id=ANY($1)",&[&ids]).await.unwrap();
        client.db.execute("DELETE FROM game.items WHERE item_id=ANY($1)",&[&ids]).await.unwrap();
    }
}
