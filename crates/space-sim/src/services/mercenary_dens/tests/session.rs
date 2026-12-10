//! Real TCP fixture connections and lawful live/cold space placement.
//! Uses the original Client session/presence and ordered actor actions, reading
//! character/account/item authority from the dedicated database. Unlike the
//! Hub-only constructor, both accounts need their real role and a stable capture
//! sender installed before the first identity publication. No production
//! visibility or transport behavior is changed; station placement is not modeled.
use super::Fixture;
use crate::{client::Client,space::World};
use infinity_core::{session::OnlineSession,vector::V3};
use infinity_storage::dao::{characters,accounts,items};
use marshal::Value;
use std::sync::Arc;

pub(super) async fn connect(f:&Fixture,pilot:usize)->(Client,tokio::net::TcpStream,tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>) {
    let character=f.ids.characters[pilot];
    let user=characters::persistence::user_for_character(&f.resources.db,character).await.unwrap().unwrap();
    let role=accounts::authentication::role(&f.resources.db,user).await.unwrap().unwrap();
    let location=characters::ship::current(&f.resources.db,character).await.unwrap().unwrap();
    let (ship,system)=(location.ship.unwrap(),location.system.unwrap());
    assert!(location.station.is_none());
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer=tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (stream,address)=listener.accept().await.unwrap();
    let config=Arc::new(infinity_config::Config::default());
    let chat=crate::chat::Hub::new(&config.chat.domain,f.resources.db.clone(),f.resources.world.clone());
    let login=crate::handshake::Login {user_id:user,user_name:"fixture".into(),role,client_id:character,session_id:character,language_id:"EN".into()};
    let mut client=Client::new(infinity_wire::conn::Conn::new(stream,address),config,f.resources.db.clone(),f.resources.sde.clone(),chat,f.resources.world.clone(),login);
    let (notify_tx,notify_rx)=tokio::sync::mpsc::unbounded_channel();
    client.notify_tx=notify_tx;
    let map=f.resources.sde.map.system(system).unwrap();
    client.change_session(vec![("userid",Value::Int(user)),("role",Value::Int(role)),("charid",Value::Int(character)),
        ("shipid",Value::Int(ship)),("corpid",Value::Int(location.corporation)),
        ("allianceid",location.alliance.map(Value::Int).unwrap_or(Value::None)),("stationid",Value::None),
        ("solarsystemid",Value::Int(system)),("solarsystemid2",Value::Int(system)),
        ("constellationid",Value::Int(map.constellation_id.unwrap())),("regionid",Value::Int(map.region_id.unwrap()))]);
    assert_eq!(f.resources.world.online_session(character),OnlineSession::from_session(&client.session));
    (client,peer,notify_rx)
}

async fn vacant(world:&World,system:i64,ship:i64) {
    assert!(world.with(system,move |s|s.ball(ship).is_none()&&s.combat_membership_generation(ship).is_none()
        &&s.combat_phase(ship).is_none()&&s.resident_fit(ship,|_,_|()).is_none()
        &&!s.has_loaded_obligations(ship)&&s.capture_module_conditions(&[ship]).is_empty()).await.unwrap(),
        "cold admission cannot overwrite the selected ship or its admitted obligations");
}

pub(super) async fn place(f:&Fixture,c:&mut Client,system:i64,position:V3) {
    let before=OnlineSession::from_session(&c.session).unwrap();
    let (character,ship,source)=(before.character_id,before.ship_id.unwrap(),before.system_id.unwrap());
    assert_eq!(f.resources.world.online_session(character),Some(before.clone()));
    if source!=system {
        c.leave_world().await.expect("real logout settles the current selected ship before cold travel");
        c.change_session(vec![("charid",Value::None),("shipid",Value::None),("stationid",Value::None),
            ("solarsystemid",Value::None),("solarsystemid2",Value::None),("constellationid",Value::None),
            ("regionid",Value::None),("corpid",Value::None),("allianceid",Value::None),("warfactionid",Value::None)]);
        vacant(&f.resources.world,source,ship).await;
        f.resources.world.system(system).await.unwrap();vacant(&f.resources.world,system,ship).await;
        let map=f.resources.sde.map.system(system).unwrap();let (constellation,region)=(map.constellation_id.unwrap(),map.region_id.unwrap());
        f.resources.db.transaction(|tx,_:&mut ()|Box::pin(async move {
            assert!(characters::ship::relocate(tx,character,ship,None,source,None,system,constellation,region).await?);
            assert_eq!(tx.execute("UPDATE game.items SET location_id=$3,x=$4,y=$5,z=$6 WHERE item_id=$1 AND owner_id=$2 AND location_id=$7 AND flag_id=0 AND singleton AND quantity=1",
                &[&ship,&character,&system,&position[0],&position[1],&position[2],&source]).await?,1);
            Ok::<_,infinity_storage::Error>(())
        }),|(),()|async {Ok(())}).await.unwrap();
        let item=items::loading::load_items(&f.resources.db,items::loading::ItemQuery::Id(ship)).await.unwrap().pop().unwrap();
        let hull=items::space_ships::FreeShip {item_id:ship,type_id:item.type_id,owner_id:character,
            corporation_id:before.corporation_id.unwrap(),alliance_id:before.alliance_id.unwrap_or(-1),pos:position};
        let cold=crate::services::crimewatch::law::LawCold::acquire(&f.resources.world).await;
        let mut prepared=crate::services::ship::balls::piloted(&f.resources.db,f.resources.sde.clone(),&hull,character,0.0).await.unwrap();
        crate::services::ship::balls::bind_law(&mut prepared,&f.resources.world,&cold).await.unwrap();
        f.resources.world.with(system,move |s|prepared.install(s,|s,ball|s.add_ship(ball))).await.unwrap();drop(cold);
        c.change_session(vec![("charid",Value::Int(character)),("shipid",Value::Int(ship)),("corpid",Value::Int(before.corporation_id.unwrap())),
            ("allianceid",before.alliance_id.map(Value::Int).unwrap_or(Value::None)),
            ("warfactionid",before.faction_id.map(Value::Int).unwrap_or(Value::None)),("stationid",Value::None),
            ("solarsystemid",Value::Int(system)),("solarsystemid2",Value::Int(system)),
            ("constellationid",Value::Int(constellation)),("regionid",Value::Int(region))]);
    }
    // MODE_STOP can still retain collision momentum. Ordinary navigation and
    // physics must settle it before placing a fixture outside both spheres.
    crate::services::ship::movement(&infinity_service::identity::Identity::from_session(&c.session),
        &f.resources.world,Some(system),crate::space::system::navigation::NavigationCommand::Stop).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(150),async {
        loop {
            let stopped=f.resources.world.with(system,move |s|s.ball(ship).map(|ball|
                ball.mode==crate::space::MODE_STOP&&crate::space::len(ball.state_at(s.now_ms()).1)<0.1)).await.flatten();
            if stopped==Some(true) {break;}
            assert!(stopped.is_some(),"the selected ship cannot disappear while stopping");
            assert!(f.resources.world.after(system,200).await);
        }
    }).await.expect("real residual collision momentum must decay before fixture placement");
    let (receipt,applied)=f.resources.world.with(system,move |s| {
        let (reply,receipt)=tokio::sync::oneshot::channel();
        let (done,applied)=tokio::sync::oneshot::channel();
        s.set_ball_position(ship,position,move |ball,_| {
            let accepted=ball.char_id==Some(character);let _=reply.send(accepted);accepted
        });
        s.command(ship,move |ball,_,_| {let _=done.send((ball.pos,ball.vel));Vec::new()});
        (receipt,applied)
    }).await.unwrap();
    let (accepted,(actual,velocity))=tokio::time::timeout(std::time::Duration::from_secs(5),async {
        (receipt.await.unwrap(),applied.await.unwrap())
    }).await.expect("ordered stationary placement receipt");
    assert!(accepted);assert_eq!(actual,position);assert!(crate::space::len(velocity)<0.1);
    assert_eq!(f.resources.world.online_session(character),OnlineSession::from_session(&c.session));
}
