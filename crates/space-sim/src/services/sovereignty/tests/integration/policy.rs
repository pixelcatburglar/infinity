//! Real bound RPC policy flow; long deadlines enter the same kernel with an
//! explicitly captured time, not shortened production content or edited rows.
use infinity_core::{consts::FILETIME_DAY, time::filetime_now};
use infinity_service::{call::CallError, values::value_field};
use infinity_storage::dao::sovereignty::{policy, windows};
use crate::services::sovereignty::{deploy::{self, DeployRequest}, policy::council::{self, Action}, recovery};
use marshal::Value;
use super::{fixture::Fixture, native, scenarios};

fn capture(f: &Fixture, id: &str, method: &str, value: &Value, facts: serde_json::Value) {
    let record = serde_json::json!({"id":id,"test":"capital_prime_and_frozen_window_player_flow","service":"allianceRegistry","method":method,
        "notification":if method=="OnUpdateCapitalInfo" { serde_json::json!({"event":method,"recipient":f.ids.characters[0]}) } else { serde_json::Value::Null },
        "session":{"charid":f.ids.characters[0],"corpid":f.ids.corps[0],"allianceid":f.ids.alliances[0]},"facts":facts});
    super::capture::record("INFINITY_SOV_POLICY_CAPTURE_DIR", id, value, record);
}

pub(super) async fn run(f: &Fixture) {
    let ids = f.ids;
    let r = &f.resources;
    let mut claim_windows = Vec::new();
    for pilot in [0,1] {
        let hub = deploy::deploy(r.clone(), f.identity(pilot), DeployRequest { source_item_id:ids.sources[pilot],quantity:1,whose_behalf:None }).await.unwrap().item_id;
        scenarios::claim_for(f,hub,pilot).await;
        let claim = infinity_storage::dao::sovereignty::systems::read(&r.db,ids.systems[pilot]).await.unwrap().unwrap();
        let at = claim.claim_time.unwrap();
        let first_day = windows::read_day(&r.db,claim.system_id,claim.ownership_epoch,infinity_core::time::filetime_day_start(at)).await.unwrap().expect("claim commits its current-day window");
        assert_eq!(first_day.frozen_at,at);
        assert_eq!(first_day.capital,pilot==0);
        assert_eq!(first_day.prime_hour,crate::lua::content_policy("sovereignty").unwrap().initial_prime().unwrap());
        claim_windows.push(first_day);
    }
    let alliance = ids.alliances[0];
    let binding = Value::tuple([Value::Int(alliance),Value::Int(1)]);
    let kwargs = Value::Dict(vec![]);
    let (mut client,_peer) = native::client(f,0,ids.systems[0]).await;
    let (mut member,_member_peer) = native::client(f,1,ids.systems[1]).await;
    let (notice_tx,mut notices) = tokio::sync::mpsc::unbounded_channel();
    r.world.register_pilot(ids.characters[0],notice_tx);
    r.world.set_online_session(ids.characters[0],Some(infinity_core::session::OnlineSession { corp_account_key: None,
        character_id:ids.characters[0],user_id:Some(ids.account),session_id:ids.characters[0],
        ship_id:Some(ids.ships[0]),station_id:None,system_id:Some(ids.systems[0]),
        corporation_id:Some(ids.corps[0]),alliance_id:Some(alliance),faction_id:None,
        fleet_id:None,role:0,corporation_role:infinity_core::consts::ROLE_DIRECTOR,
    }));
    let initial = native::call(&mut client,"allianceRegistry","GetCapitalSystemInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    assert_eq!(value_field(&initial,"currentCapitalSystem"),Some(&Value::Int(ids.systems[0])));
    let initial_row = policy::read(&r.db,alliance).await.unwrap().unwrap();
    assert_eq!(initial_row.capital_change_not_before,initial_row.last_capital_changed_at.map(|at| at+30*FILETIME_DAY));
    assert!(matches!(native::call(&mut member,"allianceRegistry","SetCapitalSystem",&[Value::Int(ids.systems[1])],true,Some(&binding),&kwargs).await,Err(CallError::User{..})));
    assert!(matches!(native::call(&mut client,"allianceRegistry","SetPrimeHour",&[Value::Int(8)],true,Some(&binding),&kwargs).await,Err(CallError::User{..})));
    native::call(&mut client,"allianceRegistry","SetCapitalSystem",&[Value::Int(ids.systems[1])],true,Some(&binding),&kwargs).await.unwrap();
    let queued = policy::read(&r.db,alliance).await.unwrap().unwrap();
    let capital_notice = std::iter::from_fn(|| notices.try_recv().ok()).find(|(event,_)| event=="OnUpdateCapitalInfo").expect("committed pending transition notification");
    native::call(&mut client,"allianceRegistry","SetCapitalSystem",&[Value::Int(ids.systems[1])],true,Some(&binding),&kwargs).await.unwrap();
    assert_eq!(policy::read(&r.db,alliance).await.unwrap().unwrap(),queued);
    assert!(!std::iter::from_fn(|| notices.try_recv().ok()).any(|(event,_)| event=="OnUpdateCapitalInfo"),"same candidate/epoch must not publish a second transition");
    let capital = native::call(&mut client,"allianceRegistry","GetCapitalSystemInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    assert_eq!(value_field(&capital,"newCapitalSystemValidAfter"),Some(&Value::Int(queued.pending_effective_at.unwrap())));
    capture(f,"capital-pending","GetCapitalSystemInfo",&capital,serde_json::json!({"current":ids.systems[0],"pending":ids.systems[1],"due":queued.pending_effective_at}));
    capture(f,"capital-notice","OnUpdateCapitalInfo",&Value::Tuple(capital_notice.1),serde_json::json!({"response":"capital-pending"}));
    native::call(&mut client,"allianceRegistry","CancelCapitalSystemTransition",&[],true,Some(&binding),&kwargs).await.unwrap();
    let cancelled = policy::read(&r.db,alliance).await.unwrap().unwrap();
    assert!(cancelled.pending_capital_system.is_none());
    assert_eq!(cancelled.capital_change_not_before,queued.capital_change_not_before);
    recovery::recover(r).await.unwrap();
    crate::space::sovereignty::open(&r.world);
    assert_eq!(policy::read(&r.db,alliance).await.unwrap().unwrap(),cancelled);
    let capital = native::call(&mut client,"allianceRegistry","GetCapitalSystemInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    assert_eq!(value_field(&capital,"newCapitalSystem"),Some(&Value::None));
    capture(f,"capital-cancelled","GetCapitalSystemInfo",&capital,serde_json::json!({"current":ids.systems[0],"pending":null,"due":null}));
    native::call(&mut client,"allianceRegistry","SetPrimeHour",&[Value::Int(21)],true,Some(&binding),&kwargs).await.unwrap();
    let prime_row = policy::read(&r.db,alliance).await.unwrap().unwrap();
    let prime = native::call(&mut client,"allianceRegistry","GetPrimeTimeInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    capture(f,"prime-pending","GetPrimeTimeInfo",&prime,serde_json::json!({"current":12,"pending":21,"due":prime_row.prime_valid_after}));
    let now = filetime_now();
    crate::services::sovereignty::windows::freeze(r,alliance,now).await.unwrap();
    let epoch = infinity_storage::dao::sovereignty::systems::read(&r.db,ids.systems[0]).await.unwrap().unwrap().ownership_epoch;
    let frozen = windows::read(&r.db,ids.systems[0],epoch,now).await.unwrap();
    let expected_count = 1 + usize::from(claim_windows[0].ends_at >= now);
    assert_eq!(frozen.len(),expected_count);
    assert!(frozen.iter().any(|row|row.day==infinity_core::time::filetime_day_start(now)+FILETIME_DAY));
    for first_day in &claim_windows {
        assert_eq!(windows::read_day(&r.db,first_day.system_id,first_day.ownership_epoch,first_day.day).await.unwrap().as_ref(),Some(first_day),"next-day freeze preserves the claim-day snapshot");
    }
    assert!(frozen[0].capital && frozen[0].prime_hour==12);
    recovery::recover(r).await.unwrap();
    crate::space::sovereignty::open(&r.world);
    assert_eq!(windows::read(&r.db,ids.systems[0],epoch,now).await.unwrap(),frozen);
    let frozen_wire = native::call(&mut client,"allianceRegistry","GetAllianceSovereigntyStructuresInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    assert_eq!(marshal::loads(&marshal::dumps(&frozen_wire)).unwrap(),frozen_wire);
    let Value::Tuple(parts) = &frozen_wire else { panic!("alliance sovereignty tuple expected") };
    let Value::Reduce { data,.. } = &parts[0] else { panic!("structure rowset expected") };
    let args = data.items().unwrap()[1].items().unwrap();
    let row = args[1].items().unwrap().iter().find(|row| {
        let Value::DbRow { descriptor,.. } = row else { return false };
        marshal::DbRowDescriptor::from_value(descriptor).unwrap().get(row,"solarSystemID")==Some(Value::Int(ids.systems[0]))
    }).unwrap();
    let Value::DbRow { descriptor,.. } = row else { unreachable!() };
    let header = marshal::DbRowDescriptor::from_value(descriptor).unwrap();
    assert_eq!(header.get(row,"vulnerableStartTime"),Some(Value::Int(frozen[0].starts_at)));
    assert_eq!(header.get(row,"vulnerableEndTime"),Some(Value::Int(frozen[0].ends_at)));
    assert_eq!(header.get(row,"vulnerabilityOccupancyLevel"),Some(Value::Float(frozen[0].adm)));
    council::run(r,None,alliance,Action::Advance,prime_row.prime_valid_after.unwrap()).await.unwrap();
    assert_eq!(windows::read(&r.db,ids.systems[0],epoch,now).await.unwrap(),frozen);
    native::call(&mut client,"allianceRegistry","SetCapitalSystem",&[Value::Int(ids.systems[1])],true,Some(&binding),&kwargs).await.unwrap();
    let pending = policy::read(&r.db,alliance).await.unwrap().unwrap();
    let applied = pending.pending_effective_at.unwrap()+10*FILETIME_DAY;
    council::run(r,None,alliance,Action::Advance,applied).await.unwrap();
    let current = policy::read(&r.db,alliance).await.unwrap().unwrap();
    assert_eq!((current.current_capital_system,current.last_capital_changed_at,current.capital_change_not_before),(Some(ids.systems[1]),Some(applied),Some(applied+30*FILETIME_DAY)));
    let count: i64 = r.db.query_one("SELECT count(*) AS n FROM game.notifications WHERE receiver_id=$1 AND type_id=165",&[&ids.characters[0]]).await.unwrap().get("n");
    assert_eq!(count,2);
    council::run(r,None,alliance,Action::Advance,applied+1).await.unwrap();
    let repeated: i64 = r.db.query_one("SELECT count(*) AS n FROM game.notifications WHERE receiver_id=$1 AND type_id=165",&[&ids.characters[0]]).await.unwrap().get("n");
    assert_eq!(repeated,count);
    assert_eq!(windows::read(&r.db,ids.systems[0],epoch,now).await.unwrap(),frozen);
    assert_eq!(native::call(&mut client,"allianceRegistry","GetAllianceSovereigntyStructuresInfo",&[],true,Some(&binding),&kwargs).await.unwrap(),frozen_wire);
    let prime = native::call(&mut client,"allianceRegistry","GetPrimeTimeInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    capture(f,"prime-effective","GetPrimeTimeInfo",&prime,serde_json::json!({"current":21,"pending":null,"due":null}));
    let public = native::call(&mut client,"allianceRegistry","GetAlliance",&[Value::Int(alliance)],false,None,&kwargs).await.unwrap();
    let Value::DbRow{descriptor,..} = &public else { panic!("alliance row expected") };
    assert_eq!(marshal::DbRowDescriptor::from_value(descriptor).unwrap().get(&public,"currentCapital"),Some(Value::Int(ids.systems[1])));
    native::call(&mut client,"allianceRegistry","DeleteMember",&[Value::Int(ids.corps[1])],true,Some(&binding),&kwargs).await.unwrap();
    let lost = policy::read(&r.db,alliance).await.unwrap().unwrap();
    assert!(lost.current_capital_system.is_none());
    assert_eq!(lost.pending_capital_system,Some(ids.systems[0]));
    assert!(lost.pending_effective_at.unwrap()>=current.capital_change_not_before.unwrap());
    let capital = native::call(&mut client,"allianceRegistry","GetCapitalSystemInfo",&[],true,Some(&binding),&kwargs).await.unwrap();
    capture(f,"capital-lost","GetCapitalSystemInfo",&capital,serde_json::json!({"current":null,"pending":ids.systems[0],"due":lost.pending_effective_at}));
}
