//! MTO-only initial ships, sharing the existing identity, SDE, host and admission.
//! Included below the sovereignty fixture so private state stays private. All
//! selected-ship rows and positions commit before the first system actor loads.
use super::*;

impl Fixture {
    pub(in crate::services::sovereignty::tests::integration) async fn new_mto(recorded: Arc<Mutex<Recorded>>) -> Self {
        Self::build(recorded,false,infinity_core::consts::GM_ROLES,true,false,true).await
    }

    pub(in crate::services::sovereignty::tests::integration) async fn admit_mto(&self, system:i64) {
        assert!(self.resources.world.with(system,|_|()).await.is_none());
        let began=std::time::Instant::now();
        let ids=self.ids;
        let body=self.resources.sde.map.system(system).unwrap();
        let map=(body.constellation_id,body.region_id);
        let origin=star_position(&self.resources.sde,system);
        let hull=crate::services::tests::fixture::combat::named(&self.resources.sde,"Caracal Navy Issue");
        let spacing=f64::from(self.resources.sde.types.get(hull).unwrap().radius.unwrap())*2.0+1000.0;
        let positions:[[f64;3];3]=std::array::from_fn(|index|[origin[0],origin[1]+index as f64*spacing,origin[2]]);
        let hubs=infinity_storage::dao::sovereignty::structures::snapshots(&self.resources.db,Some(system),None).await.unwrap();
        let [claimed]=hubs.as_slice() else {panic!("MTO initial system must have exactly one claimed Hub");};
        let (hub,epoch)=(claimed.structure.item_id,claimed.system.ownership_epoch);
        let version=crate::lua::content_policy("sov_upgrades").unwrap().sov_upgrades().unwrap().version.clone();
        let now=infinity_core::time::filetime_now();
        self.resources.db.transaction(|tx,_:&mut ()| {
            let version=version.clone();
            Box::pin(async move {
            infinity_storage::dao::sov_upgrades::initialize(tx,hub,epoch,now,&version).await?;
            for (index,position) in positions.into_iter().enumerate() {
                position_pilot(tx,ids,index,system,map,position).await?;
            }
            Ok::<_,infinity_storage::Error>(())
        })},|value,()|async move {Ok(value)}).await.unwrap();
        // A managed Hub's initial resource state uses the same den/network reconciler as completion.
        crate::services::mercenary_dens::recovery::recover_all(&self.resources.db,&self.resources.sde,&self.resources.world).await.unwrap();
        let infrastructure=infinity_storage::dao::sov_upgrades::read(&self.resources.db,hub).await.unwrap().expect("MTO managed Hub initial state");
        assert_eq!(infrastructure.epoch,epoch);
        let definitions=crate::services::skyhooks::production::current().unwrap();
        let (_,workforce)=crate::services::skyhooks::queries::local_harvest(&self.resources.db,system,&definitions).await.unwrap();
        assert_eq!(infrastructure.workforce,workforce,"initial Hub resources must be reconciled before admission");
        for (index,position) in positions.into_iter().enumerate() {
            self.admit_pilot(index,ids.ships[index],system,position).await;
        }
        eprintln!("MTO fixture phase=initial-pilots-admitted elapsed={:?} system={system}",began.elapsed());
    }
}
