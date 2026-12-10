//! Native booster choices enter the real brain service and reload cold unchanged.
//! Slot, skill prerequisites, cutoff, duration and dogma come from startup SDE.
//! No live clocks, duration overrides or scheduler deadlines are rewritten.
use super::{*, choice_fixture::*, choice_catalogue::open_checked, choice_sources::CHOICES, choice_capture::{Capture,expected}};
use infinity_core::{consts::{dogma::{ATTR_BOOSTER_DURATION,ATTR_BOOSTERNESS,ATTR_BOOSTER_LAST_INJECTION_DATETIME},FLAG_BOOSTER},time::{filetime_now,filetime_from_dogma_days,ms_from_filetime_ticks}};
use infinity_storage::dao::items::brain;
use infinity_dogma::Key;
use serde_json::json;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real startup SDE"]
async fn bound_choice_boosters_use_real_brain_and_recover() {
    let _catalogue=std::sync::LazyLock::force(&CHOICES);
    let mut first=Scene::new().await;
    let mut second=Scene::new().await;
    let mut third=Scene::new().await;
    let result=crate::tests::catch_scenario(async {
        assert_ne!(first.actor.character,second.actor.character,"91501 and 91503 share a slot, not a character");
        for (f,ty,slot,duration) in [(&mut first,91501,206,7_200_000_i64),(&mut second,91503,206,7_200_000),(&mut third,91502,111,43_200_000)] {
            if let Some(paid)=f.paid().await {
                let paid_type=load_items(&f.db,ItemQuery::Id(paid)).await.unwrap()[0].type_id;
                let (paid_ty,count,binding)=CHOICES.iter().find(|(id,_)| *id==paid_type).unwrap().1[0];
                open_checked(f,&format!("booster-{ty}-paid"),paid,paid_type,1,paid_ty,count,binding,100).await;
            } else { f.seasonal().await; }
            assert_eq!(f.client.sde.types.attribute(ty,ATTR_BOOSTERNESS),Some(f64::from(slot)));
            assert_eq!(f.client.sde.types.attribute(ty,ATTR_BOOSTER_DURATION),Some(duration as f64));
            assert_eq!(f.client.sde.types.attribute(ty,ATTR_BOOSTER_LAST_INJECTION_DATETIME),Some(20828.125));
            let cutoff=filetime_from_dogma_days(20828.125).unwrap();
            let source=f.gm(91498,1).await;
            let item=open_checked(f,&format!("booster-{ty}"),source,91498,1,ty,1,true,200).await;
            let requirements=infinity_social::skills::requirements::requirements(&f.client.sde,ty).collect::<Vec<_>>();
            for (skill,level) in &requirements {
                invoke(&mut f.client,"slash","SlashCmd",&[Value::str(format!("/giveskill me {skill} {level}"))],None,None).await.unwrap();
            }
            let skills=infinity_storage::dao::skills::training::current(&f.db,f.actor.character).await.unwrap();
            assert!(requirements.iter().all(|&(id,level)| skills.iter().any(|s| s.type_id==id && s.level>=level)));
            let effects: &[i32]=match ty {
                91501=>&[7176,8023,8024],
                91502=>&[391,623,1190,1848,2456,2885,6763],
                91503=>&[157,159,160,161,162,172,173,174,408,2881,2882,2883,2884,2887,2888,2889,2890,2891,2892,2893,2894,2899,2900,2901,2902,2903,2904,2905,2906,2907,2908,2909,2910],
                _=>unreachable!(),
            };
            assert_eq!(f.client.sde.types.effects(ty).iter().map(|e| e.effect_id).collect::<Vec<_>>(),effects);
            // Real owned drones exercise the two owner-domain passive bonus families.
            let probe=if ty!=91503 {
                let (skill,attribute,multiplier)=if ty==91501 {(3436,64,1.05)} else {(43702,73,0.95)};
                let drone_type=f.client.sde.types.iter().find(|d| d.category_id==Some(infinity_core::consts::CATEGORY_DRONE)
                    && d.published==Some(true) && d.attribute(attribute).is_some_and(|v| v>0.0)
                    && infinity_core::consts::dogma::ATTR_REQUIRED_SKILLS.iter().any(|&a| d.attribute(a)==Some(f64::from(skill)))).expect("real drone for native passive modifier").type_id;
                let drone=f.gm(drone_type,1).await;
                let before=crate::services::fit::Fit::load_drone(&f.db,f.client.sde.clone(),f.actor.character,f.ship,drone,Vec::new(),Vec::new()).await.unwrap();
                Some((Key::Drone(drone),attribute,before.dogma.value(Key::Drone(drone),attribute),multiplier))
            } else {
                // Native effect174 applies the authored +5% operand to small projectile turrets.
                let module_type=f.client.sde.types.iter().find(|d| d.category_id==Some(infinity_core::consts::CATEGORY_MODULE)
                    && d.published==Some(true) && d.attribute(64).is_some_and(|v| v>0.0)
                    && infinity_core::consts::dogma::ATTR_REQUIRED_SKILLS.iter().any(|&a| d.attribute(a)==Some(3302.0))).expect("real small projectile turret").type_id;
                let fitting_skills=infinity_social::skills::requirements::requirements(&f.client.sde,module_type).collect::<Vec<_>>();
                for (skill,level) in fitting_skills {
                    invoke(&mut f.client,"slash","SlashCmd",&[Value::str(format!("/giveskill me {skill} {level}"))],None,None).await.unwrap();
                }
                let module=f.gm(module_type,1).await;
                invoke(&mut f.client,"slash","SlashCmd",&[Value::str(format!("/fit me {module}"))],None,None).await.unwrap();
                let fitted=load_items(&f.db,ItemQuery::Id(module)).await.unwrap().pop().unwrap();
                assert_eq!(fitted.location_id,f.ship);
                assert!(infinity_service::inventory::is_fitting_flag(fitted.flag_id));
                let before=crate::services::fit::Fit::load(&f.db,f.client.sde.clone(),f.actor.character,f.ship).await.unwrap();
                Some((Key::Module(module),64,before.dogma.value(Key::Module(module),64),1.05))
            };
            let name=format!("use-booster-{ty}");
            let old=[(infinity_core::consts::IX_LOCATION_ID.to_string(),json!(f.station)),(infinity_core::consts::IX_FLAG.to_string(),json!(infinity_core::consts::FLAG_HANGAR)),(infinity_core::consts::IX_SINGLETON.to_string(),json!(false))].into_iter().collect::<serde_json::Map<_,_>>();
            let mut capture=Capture::freeze(&name,vec![
                expected(&format!("{name}.request"),"request","dogmaIM","UseBooster",json!([[item,f.station],{}])),
                expected(&format!("{name}.response"),"response","dogmaIM","UseBooster",json!(null)),
                expected(&format!("{name}.notification"),"notification","dogmaIM","OnServerBoostersChanged",json!([])),
                expected(&format!("{name}.item-change"),"notification","dogmaIM","OnItemChange",json!([{"itemID":item,"typeID":ty,"ownerID":f.actor.character,"locationID":f.actor.character,"flagID":FLAG_BOOSTER,"quantity":-1,"stacksize":1,"singleton":1},old,null])),
            ]);
            let args=[Value::Int(item),Value::Int(f.station)];
            let started=filetime_now();
            f.clear_notifications();
            capture.record(&format!("{name}.request"),"request","dogmaIM","UseBooster",&Value::tuple([Value::Tuple(args.to_vec()),Value::Dict(vec![])]));
            let activated=invoke(&mut f.client,"dogmaIM","UseBooster",&args,Some(&Value::Int(f.actor.character)),None).await;
            if started>cutoff {
                refused(activated);
                assert_eq!(quantity(&f.db,item).await,1);
                assert!(brain::list(&f.db,f.actor.character).await.unwrap().is_empty());
                panic!("native booster {ty} cutoff is 2027-01-10T03:00:00Z; actual current FILETIME {started} exceeds {cutoff}; no bypass permitted");
            }
            assert_eq!(activated.unwrap(),Value::None);
            capture.record(&format!("{name}.response"),"response","dogmaIM","UseBooster",&Value::None);
            let notices=f.notifications();
            let changed=notices.iter().filter(|(name,_)| name=="OnServerBoostersChanged").collect::<Vec<_>>();
            assert_eq!(changed.len(),1);
            capture.record(&format!("{name}.notification"),"notification","dogmaIM","OnServerBoostersChanged",&Value::Tuple(changed[0].1.clone()));
            let item_changed=notices.iter().filter(|(name,_)| name=="OnItemChange").collect::<Vec<_>>();
            assert_eq!(item_changed.len(),1);
            assert_eq!(notices.len(),2,"all external booster outbox notifications captured");
            capture.record(&format!("{name}.item-change"),"notification","dogmaIM","OnItemChange",&Value::Tuple(item_changed[0].1.clone()));
            capture.finish();
            let row=brain::get(&f.db,f.actor.character,item).await.unwrap().unwrap();
            assert_eq!((row.type_id,row.flag_id,row.slot),(ty,FLAG_BOOSTER,Some(slot)));
            let at=row.activated_at.unwrap(); let expiry=row.expires_at.unwrap();
            assert!(at>=started && at<=filetime_now());
            assert_eq!(ms_from_filetime_ticks(expiry-at),duration);
            assert_eq!(bound(&f.db,item).await,Some(f.actor.character));
            let selected=row.effect_ids.as_ref().unwrap();
            let candidates=infinity_social::skills::brain_items::candidates(&f.client.sde,ty);
            assert!(selected.iter().all(|id| candidates.iter().any(|&(effect,_)| effect==*id)));
            assert!(selected.windows(2).all(|pair| pair[0]<pair[1]));
            let fit=crate::services::fit::Fit::load_character_at(&f.db,f.client.sde.clone(),f.actor.character,filetime_now()).await.unwrap();
            assert!(fit.dogma.nodes().contains_key(&Key::Booster(item)),"real cold dogma includes installed bound booster");
            assert_eq!(fit.dogma.value(Key::Booster(item),ATTR_BOOSTER_DURATION),duration as f64);
            assert_eq!(fit.dogma.value(Key::Booster(item),ATTR_BOOSTERNESS),f64::from(slot));
            if let Some((target,attribute,before,multiplier))=probe {
                let after=match target {
                    Key::Drone(drone)=>crate::services::fit::Fit::load_drone(&f.db,f.client.sde.clone(),f.actor.character,f.ship,drone,Vec::new(),Vec::new()).await.unwrap(),
                    _=>crate::services::fit::Fit::load(&f.db,f.client.sde.clone(),f.actor.character,f.ship).await.unwrap(),
                };
                let actual=after.dogma.value(target,attribute);
                let expected=before*multiplier;
                assert!((actual-expected).abs()<1e-8,"native booster passive modifier type={ty} target={target:?} attr={attribute} before={before} actual={actual} expected={expected}");
            }
            let wire=invoke(&mut f.client,"skillHandler","GetBoosters",&[],Some(&Value::Int(f.actor.character)),None).await.unwrap();
            // Integer dictionary keys are not string field lookups.
            let Value::Dict(entries)=&wire else { panic!("GetBoosters dictionary") };
            let installed=entries.iter().find(|(id,_)| id.as_int()==Some(item)).unwrap().1.clone();
            let Value::Instance(_,fields)=&installed else { panic!("GetBoosters KeyVal record") };
            assert_eq!(fields.get("expiryTime"),Some(&Value::Int(expiry)));
            assert_eq!(fields.get("boosterDuration"),Some(&Value::Int(duration)));
            let (mut cold,peer)=crate::services::tests::client(f.db.clone(),f.actor.character).await;
            cold.session.apply(vec![("stationid",Value::Int(f.station)),("shipid",Value::Int(f.ship))]);
            let recovered=invoke(&mut cold,"skillHandler","GetBoosters",&[],Some(&Value::Int(f.actor.character)),None).await.unwrap();
            assert_eq!(recovered,wire,"cold reconnect retains exact expiry and selected effects");
            let again=brain::get(&f.db,f.actor.character,item).await.unwrap().unwrap();
            assert!(again==row);
            assert_eq!(bound(&f.db,item).await,Some(f.actor.character));
            let cold_fit=crate::services::fit::Fit::load_character_at(&f.db,f.client.sde.clone(),f.actor.character,filetime_now()).await.unwrap();
            for attribute in [ATTR_BOOSTER_DURATION,ATTR_BOOSTERNESS,ATTR_BOOSTER_LAST_INJECTION_DATETIME] {
                assert_eq!(cold_fit.dogma.value(Key::Booster(item),attribute),fit.dogma.value(Key::Booster(item),attribute));
            }
            let conflict=f.gm(91498,1).await;
            let conflict_ty=if ty==91501 {91503} else {ty};
            let other=open_checked(f,&format!("booster-conflict-{ty}"),conflict,91498,1,conflict_ty,1,true,300).await;
            refused(invoke(&mut f.client,"dogmaIM","UseBooster",&[Value::Int(other),Value::Int(f.station)],Some(&Value::Int(f.actor.character)),None).await);
            assert_eq!(quantity(&f.db,other).await,1);
            assert_eq!(brain::list(&f.db,f.actor.character).await.unwrap().len(),1);
            drop(peer);
        }
    }).await;
    let third_cleanup=crate::tests::catch_scenario(third.clean()).await;
    let second_cleanup=crate::tests::catch_scenario(second.clean()).await;
    let first_cleanup=crate::tests::catch_scenario(first.clean()).await;
    completed(result);
    completed(third_cleanup); completed(second_cleanup); completed(first_cleanup);
}
