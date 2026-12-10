//! Complete native catalogues, real paid acquisition and durable opening replay.
//! Uses startup SDE and game assets; deferred content remains an atomic refusal.
use super::{*, choice_fixture::*, choice_sources::{CHOICES, UNRESOLVED}, choice_capture::{self, Capture, expected}};
use serde_json::json;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real startup SDE"]
async fn choice_catalogue_atomic_replay_and_reward_routes() {
    let _catalogue=std::sync::LazyLock::force(&CHOICES);
    let mut f = Scene::new().await;
    let result = crate::tests::catch_scenario(async {
        let session_id=f.client.session.sid;
        assert_eq!(CHOICES.len(),71);
        assert_eq!(UNRESOLVED.len(),102);
        assert_eq!(CHOICES.iter().map(|(_,options)| options.len()).sum::<usize>(),499);
        let mut actual = f.client.sde.crates.iter().filter_map(|d| d.choices().ok().filter(|v| !v.is_empty()).map(|_| d.type_id)).collect::<Vec<_>>();
        let mut expected_ids = CHOICES.iter().map(|(id,_)| *id).collect::<Vec<_>>();
        actual.sort_unstable(); expected_ids.sort_unstable();
        assert_eq!(actual,expected_ids,"every complete native custom definition, independently enumerated");
        f.seasonal().await;
        if let Some(paid)=f.paid().await {
            let paid_type = load_items(&f.db,ItemQuery::Id(paid)).await.unwrap()[0].type_id;
            let &(ty,count,binding) = &CHOICES.iter().find(|(id,_)| *id == paid_type).unwrap().1[0];
            open_checked(&mut f,"paid-choice",paid,paid_type,1,ty,count,binding,100).await;
        }
        for (index,(crate_type,options)) in CHOICES.iter().enumerate() {
            let crate_type=*crate_type;
            let projected = f.client.sde.crates.get(crate_type).unwrap().choices().unwrap();
            let mut values = projected.iter().map(|c| (c.type_id,c.quantity,c.soulbound)).collect::<Vec<_>>();
            let mut independent = options.to_vec(); values.sort_unstable(); independent.sort_unstable();
            assert_eq!(values,independent,"native type {crate_type}");
            let source = f.gm(crate_type,1).await;
            let preview = invoke(&mut f.client,"crateService","CustomGetLootFromFixedCrate",&[Value::Int(source)],None,None).await.unwrap();
            let mut rows = preview.items().unwrap().iter().map(|v| { let row=v.items().unwrap(); (row[0].as_int().unwrap(),row[1].as_int().unwrap()) }).collect::<Vec<_>>();
            rows.sort_unstable();
            let mut expected_rows = options.iter().map(|&(id,q,_)| (i64::from(id),q)).collect::<Vec<_>>(); expected_rows.sort_unstable();
            assert_eq!(rows,expected_rows);
            let &(ty,count,binding) = &options[0];
            open_checked(&mut f,&format!("catalogue-{crate_type}"),source,crate_type,1,ty,count,binding,1000+i64::try_from(index).unwrap()).await;
        }
        for (crate_type,options) in CHOICES.iter().filter(|(id,_)| [72409,72410].contains(id)) {
            let source = f.gm(*crate_type,4).await;
            for (index,&(ty,count,binding)) in options.iter().enumerate() {
                open_checked(&mut f,&format!("mandatory-{crate_type}-{ty}"),source,*crate_type,4-i64::try_from(index).unwrap(),ty,count,binding,2000+i64::from(*crate_type)*10+i64::try_from(index).unwrap()).await;
            }
            let args = [Value::Int(source),Value::Int(i64::from(options[0].0))];
            let key=f.key(3000+i64::from(*crate_type));
            let first=invoke(&mut f.client,"crateService","CustomOpenCrate",&args,None,Some(key)).await.unwrap();
            assert_eq!(quantity(&f.db,source).await,0);
            let before=load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap();
            f.client.outbox.clear();
            assert_eq!(invoke(&mut f.client,"crateService","CustomOpenCrate",&args,None,Some(key)).await.unwrap(),first);
            assert!(f.client.outbox.is_empty());
            let after=load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap();
            assert_eq!(before.iter().map(|i| (i.item_id,i.quantity)).collect::<Vec<_>>(),after.iter().map(|i| (i.item_id,i.quantity)).collect::<Vec<_>>());
            refused(invoke(&mut f.client,"crateService","CustomOpenCrate",&[Value::Int(source),Value::Int(i64::from(options[1].0))],None,Some(key)).await);
            let fresh=infinity_service::call::RequestKey { session_id, call_id:4000+i64::from(*crate_type) };
            refused(invoke(&mut f.client,"crateService","CustomOpenCrate",&args,None,Some(fresh)).await);
        }
        let source=f.gm(72409,2).await;
        refused(invoke(&mut f.client,"crateService","CustomOpenCrate",&[Value::Int(source),Value::Int(64093)],None,None).await);
        assert_eq!(quantity(&f.db,source).await,2);
        for (index,args) in [vec![Value::Int(source)],vec![Value::Int(source),Value::None],vec![Value::Int(source),Value::Int(1)],vec![Value::Int(source),Value::Int(64093),Value::Int(2)]].iter().enumerate() {
            f.client.outbox.clear();
            let key=infinity_service::call::RequestKey { session_id, call_id:5000+i64::try_from(index).unwrap() };
            refused(invoke(&mut f.client,"crateService","CustomOpenCrate",args,None,Some(key)).await);
            assert_eq!(quantity(&f.db,source).await,2); assert!(f.client.outbox.is_empty());
        }
        for method in ["OpenCrate","ClaimLootFromCrateStack"] {
            let key=infinity_service::call::RequestKey { session_id, call_id:5100 };
            refused(invoke(&mut f.client,"crateService",method,&[Value::Int(source),Value::Int(1)],None,Some(key)).await);
            assert_eq!(quantity(&f.db,source).await,2);
        }
        for (index,ty) in UNRESOLVED.iter().copied().chain([49708]).enumerate() {
            let source=f.gm(ty,1).await;
            f.client.outbox.clear();
            let key=infinity_service::call::RequestKey { session_id, call_id:6000+i64::try_from(index).unwrap() };
            refused(invoke(&mut f.client,"crateService","OpenCrate",&[Value::Int(source)],None,Some(key)).await);
            let key=infinity_service::call::RequestKey { session_id, call_id:7000+i64::try_from(index).unwrap() };
            refused(invoke(&mut f.client,"crateService","CustomOpenCrate",&[Value::Int(source),Value::Int(64093)],None,Some(key)).await);
            assert_eq!(quantity(&f.db,source).await,1); assert!(f.client.outbox.is_empty());
        }
        let args=[Value::Int(source),Value::Int(1)];
        let error=json!([infinity_core::messages::MSG_CUSTOM_NOTIFY,{"notify":infinity_core::messages::crates::INVALID_SOURCE}]);
        let mut capture=Capture::freeze("invalid-choice",vec![expected("invalid-choice.request","request","crateService","CustomOpenCrate",json!([[source,1],{}])),expected("invalid-choice.error","error","crateService","CustomOpenCrate",error)]);
        let key=f.key(8000);
        refused(capture.call("invalid-choice",&mut f,"crateService","CustomOpenCrate",&args,None,Some(key)).await);
        capture.finish();
    }).await;
    f.clean().await;
    completed(result);
}
pub(super) async fn open_checked(f: &mut Scene, name: &str, source: i64, crate_type: i32, source_count: i64, ty: i32, count: i64, binding: bool, call_id: i64) -> i64 {
    let key=f.key(call_id);
    let mut capture=choice_capture::opening(name,source,crate_type,source_count,ty,count,binding,f);
    let args=[Value::Int(source),Value::Int(i64::from(ty))];
    let value=capture.call(name,f,"crateService","CustomOpenCrate",&args,None,Some(key)).await.unwrap();
    let (id,evidence)=reward(f,key,ty,count,binding).await;
    f.ids.push(id);
    assert_eq!(value,Value::list([Value::tuple([Value::Int(id),Value::Int(i64::from(ty)),Value::Int(count)])]));
    assert_eq!(quantity(&f.db,source).await,source_count-1);
    capture.resolve(&format!("{name}.reward"),id,key,evidence);
    capture.finish();
    let replay_name=format!("{name}-replay");
    let mut replay=Capture::freeze(&replay_name,vec![
        expected(&format!("{replay_name}.request"),"request","crateService","CustomOpenCrate",json!([[source,ty],{}])),
        expected(&format!("{replay_name}.response"),"response","crateService","CustomOpenCrate",json!([[id,ty,count]])),
    ]);
    let before=load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap().into_iter().map(|i| (i.item_id,i.type_id,i.quantity,i.binding_owner)).collect::<Vec<_>>();
    assert_eq!(replay.call(&replay_name,f,"crateService","CustomOpenCrate",&args,None,Some(key)).await.unwrap(),value);
    assert!(f.client.outbox.is_empty(),"same real fixture request must not republish");
    replay.finish();
    let after=load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap().into_iter().map(|i| (i.item_id,i.type_id,i.quantity,i.binding_owner)).collect::<Vec<_>>();
    assert_eq!(after,before,"replayed receipt creates no additional assets or binding rows");
    id
}
