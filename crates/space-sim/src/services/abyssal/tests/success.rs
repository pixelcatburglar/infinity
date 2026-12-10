//! Solo and real invited co-op fleets clear three rooms through ordinary RPCs.
use super::{fixture::{Scene,Pilot,approach},flow,assertions,capture::Capture};
use infinity_storage::dao::abyssal::{self as dao,types::RunState};
use marshal::Value;
#[path="loot.rs"]
mod loot;
#[path="report.rs"]
mod report;

pub(super) async fn run() {
    let scene=Scene::new().await;
    let mut pilots=Vec::new();
    let result=crate::tests::catch_scenario(Box::pin(async {
        let mut capture=Capture::new("success");
        for (mode,label) in [(1,"solo"),(2,"frigate"),(3,"destroyer")] {
            Box::pin(run_mode(&scene,&mut capture,&mut pilots,mode,label)).await;
        }
        capture.finish();
    })).await;
    scene.cleanup(pilots).await;
    if let Err(panic)=result {std::panic::resume_unwind(panic);}
}

async fn run_mode(scene:&Scene,capture:&mut Capture,pilots:&mut Vec<Pilot>,mode:i64,label:&'static str) {
            let begin=pilots.len();
            pilots.push(scene.pilot(mode,true).await);
            if mode!=1 {
                pilots.push(scene.fleet_member(mode).await);
                if mode==2 {pilots.push(scene.fleet_member(mode).await);}
            }
            let (pilot,others)=pilots[begin..].split_first_mut().unwrap();
            let (mut wingman,mut late)=if mode==1 {(None,None)}else{
                let (wingman,rest)=others.split_first_mut().unwrap();
                (Some(wingman),rest.first_mut())
            };
            if let Some(wingman)=wingman.as_deref_mut() {scene.invite(pilot,wingman).await;}
            if let Some(late)=late.as_deref_mut() {scene.invite(pilot,late).await;}
            let leader_completions=completion_count(&scene.db,pilot.owner.character).await;
            let wingman_completions=if let Some(wingman)=wingman.as_deref() {
                completion_count(&scene.db,wingman.owner.character).await
            }else{0};
            if mode==1 {
                let assets=assertions::Assets::read(&scene.db,pilot.owner.character).await;
                // A real owned ship is not a filament; no missing-ID synthetic row.
                let ship=pilot.owner.ship;
                flow::call(capture,pilot,"owned-non-filament-rejected".into(),"AbyssalEntranceDeployment",
                    vec![Value::Int(ship),Value::Int(mode)],vec!["entry-rejection"],flow::refusal(3),true).await;
                assert_eq!(assertions::Assets::read(&scene.db,pilot.owner.character).await,assets);
                assert!(dao::members::for_character(&scene.db,pilot.owner.character).await.unwrap().is_none());
                report::run(scene,capture,pilot).await;
            }
            let entered=if let Some(wingman)=wingman.as_deref_mut() {
                flow::deploy_coop(scene,capture,pilot,wingman,late.as_deref_mut(),label,vec![label]).await
            }else{flow::deploy(scene,capture,pilot,label,vec![label]).await};
            let run=entered.run_id;
            flow::ready(capture,pilot,&format!("{label}-initial-ready"),vec![]).await;
            if let Some(wingman)=wingman.as_deref_mut() {
                flow::ready(capture,wingman,&format!("{label}-wingman-initial-ready"),vec![]).await;
            }
            let mut jettisoned=None;
            for room in 1..=3 {
                assertions::member(&pilot.client,run,room).await;
                super::fixture::sustain::start(&mut pilot.client,pilot.mode).await;
                if let Some(wingman)=wingman.as_deref_mut() {
                    assertions::member(&wingman.client,run,room).await;
                    assert_eq!(wingman.client.session.int("solarsystemid"),pilot.client.session.int("solarsystemid"));
                    super::fixture::sustain::start(&mut wingman.client,wingman.mode).await;
                    if mode==3 && room==2 {
                        let before=dao::members::get(&scene.db,run,wingman.owner.character).await.unwrap().unwrap();
                        let fleet=crate::services::fleets::loot_fleet(wingman.owner.character).unwrap();
                        super::fixture::fleet_call(wingman,fleet,"LeaveFleet",&[]).await;
                        assert!(crate::services::fleets::loot_fleet(wingman.owner.character).is_none());
                        assert!(wingman.client.session.int("fleetid").is_none());
                        assert_eq!(dao::members::get(&scene.db,run,wingman.owner.character).await.unwrap(),Some(before));
                        assertions::member(&wingman.client,run,room).await;
                    }
                }
                let gate=flow::gate(scene,pilot,room).await;
                approach(&mut pilot.client,gate).await;
                let method=if room==3 {"AbyssalEndGateActivation"}else{"AbyssalGateActivation"};
                if mode==1 && room==1 {
                    let before=dao::members::get(&scene.db,run,pilot.owner.character).await.unwrap().unwrap();
                    flow::call(capture,pilot,"uncleared-gate-rejected".into(),method,vec![Value::Int(gate)],
                        vec!["uncleared-gate"],flow::refusal(28),true).await;
                    assert_eq!(dao::members::get(&scene.db,run,pilot.owner.character).await.unwrap(),Some(before));
                    assertions::member(&pilot.client,run,room).await;
                }
                if let Some(wingman)=wingman.as_deref_mut() {flow::clear_pair(scene,pilot,wingman,room).await;}
                else {flow::clear(scene,pilot,room).await;}
                if mode==1 && room==1 {jettisoned=Some(loot::take(scene,capture,pilot).await);}
                approach(&mut pilot.client,gate).await;
                let completion_before=completion_count(&scene.db,pilot.owner.character).await;
                flow::call(capture,pilot,format!("{label}-room-{room}-gate"),method,vec![Value::Int(gate)],
                    vec![],Value::None,false).await;
                if room<3 {
                    assert_eq!(completion_count(&scene.db,pilot.owner.character).await,completion_before,"no completion for inner gate");
                    assert_eq!(dao::runs::get(&scene.db,run).await.unwrap().unwrap().deadline,entered.deadline);
                }else{
                    assert_eq!(completion_count(&scene.db,pilot.owner.character).await,completion_before+1,"one real completion on successful third-room return");
                }
                if room==1 && mode!=1 {
                    let closed=dao::runs::get(&scene.db,run).await.unwrap().unwrap();
                    assert!(!closed.entrance_open,"first inner jump closes the origin entrance");
                    if let Some(late)=late.as_deref_mut() {
                        assert_eq!(late.client.session.int("solarsystemid"),Some(scene.origin));
                        let entrance=dao::objects::list(&scene.db,run).await.unwrap().into_iter()
                            .find(|o|o.kind==dao::types::ObjectKind::Entrance).unwrap().object_id;
                        approach(&mut late.client,entrance).await;
                        let before=assertions::Assets::read(&scene.db,pilot.owner.character).await.rows;
                        flow::call(capture,late,format!("{label}-late-entrance-closed"),"AbyssalEntranceGateActivation",
                            vec![Value::Int(entrance)],vec!["entry-rejection"],flow::refusal(28),true).await;
                        assert_eq!(assertions::Assets::read(&scene.db,pilot.owner.character).await.rows,before,"closed entrance never refunds keys");
                        assert!(infinity_storage::dao::items::inventory::type_id(&scene.db,pilot.key).await.unwrap().is_none());
                        assert_eq!(dao::members::get(&scene.db,run,late.owner.character).await.unwrap().unwrap().state,dao::types::MemberState::Excluded);
                    }
                }
                if let Some(wingman)=wingman.as_deref_mut() {
                    if room==3 {
                        assert_eq!(dao::runs::get(&scene.db,run).await.unwrap().unwrap().state,RunState::Running,
                            "leader return cannot complete a run with a wingman inside");
                        assertions::member(&wingman.client,run,3).await;
                    }else{
                        assertions::member(&wingman.client,run,room).await;
                    }
                    approach(&mut wingman.client,gate).await;
                    let before=completion_count(&scene.db,wingman.owner.character).await;
                    flow::call(capture,wingman,format!("{label}-wingman-room-{room}-gate"),method,
                        vec![Value::Int(gate)],vec![],Value::None,false).await;
                    assert_eq!(completion_count(&scene.db,wingman.owner.character).await,before+usize::from(room==3));
                    assert_eq!(dao::runs::get(&scene.db,run).await.unwrap().unwrap().deadline,entered.deadline);
                }
            }
            let member=dao::members::get(&scene.db,run,pilot.owner.character).await.unwrap().unwrap();
            assert_eq!(member.state,dao::types::MemberState::Returned);
            assert_eq!(pilot.client.session.int("solarsystemid2"),Some(scene.origin));
            assert_eq!(pilot.client.session.int("shipid"),Some(pilot.owner.ship));
            assertions::terminal(&scene.db,run,RunState::Completed).await;
            assert_eq!(completion_count(&scene.db,pilot.owner.character).await,leader_completions+1);
            if let Some(wingman)=wingman.as_deref_mut() {
                assert_eq!(dao::members::get(&scene.db,run,wingman.owner.character).await.unwrap().unwrap().state,dao::types::MemberState::Returned);
                assert_eq!(wingman.client.session.int("solarsystemid2"),Some(scene.origin));
                assert_eq!(wingman.client.session.int("shipid"),Some(wingman.owner.ship));
                assert_eq!(completion_count(&scene.db,wingman.owner.character).await,wingman_completions+1);
                let assets=assertions::Assets::read(&scene.db,wingman.owner.character).await;
                flow::ready(capture,wingman,&format!("{label}-wingman-completed-ready"),vec!["completion-once"]).await;
                assert_eq!(completion_count(&scene.db,wingman.owner.character).await,wingman_completions+1);
                assert_eq!(assertions::Assets::read(&scene.db,wingman.owner.character).await,assets);
            }
            if let Some(late)=late.as_deref() {
                assert_eq!(dao::members::get(&scene.db,run,late.owner.character).await.unwrap().unwrap().state,dao::types::MemberState::Excluded);
                assert_eq!(completion_count(&scene.db,late.owner.character).await,0);
                assert_eq!(late.client.session.int("solarsystemid2"),Some(scene.origin));
                assert!(infinity_storage::dao::items::inventory::type_id(&scene.db,pilot.key).await.unwrap().is_none(),"unused admission is not refunded");
                let filament=scene.content.filament(entered.tier,entered.weather).unwrap();
                assert!(assertions::Assets::read(&scene.db,pilot.owner.character).await.rows.iter().all(|row|row.1!=filament),
                    "excluding the unused third seat creates no replacement filament stack");
            }
            for room in dao::rooms::list(&scene.db,run).await.unwrap() {
                assert!(infinity_storage::dao::items::loading::load_items(&scene.db,infinity_storage::dao::items::loading::ItemQuery::Location(room.system_id)).await.unwrap().is_empty(),"completed run leaves no room-local roots");
                assert!(infinity_storage::dao::items::space_items::in_system(&scene.db,room.system_id).await.unwrap().is_empty(),"completed room has no lifecycle rows");
                assert!(scene.world.with(room.system_id,|s|s.deployables_ids().is_empty()).await.unwrap_or(true),"completed room has no actor deployables");
            }
            if let Some((root,deployment))=jettisoned {
                assert!(infinity_storage::dao::items::loading::load_items(&scene.db,infinity_storage::dao::items::loading::ItemQuery::Id(root)).await.unwrap().is_empty(),"real Jettison root was reclaimed");
                assert!(infinity_storage::dao::items::space_items::get(&scene.db,root).await.unwrap().is_none());
                assert!(infinity_storage::dao::items::space_items::by_deployment(&scene.db,deployment).await.unwrap().is_none());
                assert!(infinity_storage::dao::items::space_items::receipt(&scene.db,deployment).await.unwrap().is_none(),"leased-room reclamation does not forge an ordinary terminal receipt");
                let patterns=[format!("deployable-lifecycle/{deployment}/%"),format!("deployable-lifecycle/expiry/{deployment}/%"),format!("deployable-terminal/{deployment}/%")];
                assert!(scene.db.query_opt("SELECT 1 FROM game.jobs WHERE job_id LIKE $1 OR job_id LIKE $2 OR job_id LIKE $3 LIMIT 1",&[&patterns[0],&patterns[1],&patterns[2]]).await.unwrap().is_none(),"no jobs remain for the real Jettison deployment");
            }
            let count=completion_count(&scene.db,pilot.owner.character).await;
            let assets=assertions::Assets::read(&scene.db,pilot.owner.character).await;
            flow::ready(capture,pilot,&format!("{label}-completed-ready"),vec!["completion-once"]).await;
            assert_eq!(completion_count(&scene.db,pilot.owner.character).await,count);
            assert_eq!(assertions::Assets::read(&scene.db,pilot.owner.character).await,assets,"Ready never duplicates rewards or consumes more keys");
}

async fn completion_count(db:&crate::db::Db,character:i64)->usize {
    crate::db::outbox::tests::events(db,"AbyssalRunCompleted",character).await.len()
}
