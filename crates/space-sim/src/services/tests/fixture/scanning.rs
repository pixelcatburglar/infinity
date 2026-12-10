//! Shared legal scan-fit inputs from the scanner regression fixture.
//! SDE hull 621, launcher 2083 and the three T1 scan arrays; training uses real SP.
use crate::db::Db;
/// SDE invTypes: Caracal, the published hull used by the scan fixture.
pub(in crate::services) const HULL:i32=621;
#[cfg(feature = "tests-social")]
/// SDE invTypes: Core Scanner Probe I used by the existing perfect-scan fixture.
pub(in crate::services) const PROBE:i32=30013;
pub(in crate::services) fn modules(launcher_online:bool)->[(i32,i32,bool);4]{
    [(2083,27,launcher_online),(33180,19,true),(33178,20,true),(33176,21,true)]
}
pub(in crate::services) async fn train(db:&Db,sde:&infinity_sde::Sde,character:i64){
    for(skill,level)in[(3402,3),(3412,4),(25739,2),(25810,2),(25811,2),(3334,1),(33092,3),(3330,3),(3327,2)]{
        let rank=infinity_social::skills::training::skill_type(sde,skill).rank;
        infinity_storage::dao::skills::training::set_level(db,character,skill,level,infinity_social::skills::formulas::sp_for_level(rank,i64::from(level))).await.unwrap();
    }
}
