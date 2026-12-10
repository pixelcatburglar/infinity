//! Shared real-consumer setup for persisted tactical operations.
//! Historical offers and clocks are committed before the first actor load.
//! Every future NPC retains its full production health; only real paid,
//! accepted weapon cycles may kill any target after admission.
use super::super::{Fixture, initial, calendar, service};
use infinity_storage::dao::{mercenary_dens as dens, mercenary_den_activities as activities,
    dungeon_instances as instances, items};
use infinity_core::{consts::FILETIME_SECOND, time::filetime_now};
use serde_json::{json, Value};

pub(super) struct World {
    pub site: initial::ColdSite,
    pub den: dens::Row,
    pub hub: i64,
    pub offers: Vec<activities::Row>,
}

pub(super) async fn prepare(f: &Fixture, templates: &[usize], levels: (i64, i64, i64),
    expiry_seconds: i64, clock_age_periods: i64, excluded: &[i64]) -> World {
    let site = initial::site(f, excluded).await;
    let system = site.parent.system_id;
    let hubs = super::super::super::workforce_flow::scene::claimed_at(f, &[system],
        site.saved_at - infinity_core::consts::FILETIME_DAY * 2).await;
    let policy = crate::lua::current_mercenary_activities().unwrap();
    let den_policy = service::production::current().unwrap();
    let parent = site.parent.clone();
    let now = filetime_now() / FILETIME_SECOND * FILETIME_SECOND;
    let period = policy.generation_seconds * FILETIME_SECOND;
    let first = if templates.is_empty() { now + (1-clock_age_periods)*period }
        else { now + (expiry_seconds-policy.expiry_seconds)*FILETIME_SECOND };
    let first_ordinal = templates.first().copied().unwrap_or(0) as i64;
    let sde = f.resources.sde.clone();
    let owner = f.ids.characters[0];
    let templates = templates.to_vec();
    // Freeze legitimate historical offers before the first actor load.
    // Instance creation and started state belong only to the real Start request.
    let (den, offers) = f.resources.db.transaction(|tx, _: &mut ()| {
        let (sde, parent, policy, den_policy, templates) =
            (sde.clone(), parent.clone(), policy.clone(), den_policy.clone(), templates.clone());
        Box::pin(async move {
            let type_id = den_policy.den_types[0];
            let radius = f64::from(sde.types.get(type_id).unwrap().radius.unwrap());
            let parent_radius = f64::from(sde.types.get(infinity_sde::space_components::skyhooks::TYPE_SKYHOOK).unwrap().radius.unwrap());
            let item = items::creation::positioned(tx, type_id, owner, system,
                [parent.x + parent_radius + radius + 100.0, parent.y, parent.z]).await?;
            let mut den = calendar::seed(&den_policy, now);
            den.item_id = item; den.owner_id = owner; den.system_id = system;
            den.skyhook_id = parent.item_id; den.planet_id = parent.planet_id; den.type_id = type_id;
            den.activation_at = first - (first_ordinal + 1) * period;
            let mut historical_parent = parent.clone();
            historical_parent.deployed_at = den.activation_at - period;
            assert!(infinity_storage::dao::skyhooks::save(tx, &parent, &historical_parent).await?);
            den.development = levels.0; den.anarchy = levels.1;
            den.infomorphs = levels.2;
            den.anarchy_workforce_percent = service::evolution::stage(&den_policy, levels.1).workforce_percent;
            assert!(dens::insert(tx, &den).await?);
            let mut clock = activities::clock(tx, item, first).await?;
            clock.ordinal = first_ordinal + templates.len() as i64;
            clock.next_at = first + templates.len() as i64 * period;
            activities::save_clock(tx, &clock).await?;
            let mut offers = Vec::new();
            for (ordinal, index) in templates.into_iter().enumerate() {
                let template = &policy.templates[index];
                let mut uuid = [0; infinity_core::consts::UUID_LEN];
                getrandom::fill(&mut uuid).unwrap();
                let expires_at = first + ordinal as i64 * period + policy.expiry_seconds * FILETIME_SECOND;
                let offer = activities::Row { id: infinity_content::uuid_text::format(&uuid),
                    den_id: item, owner_id: owner, system_id: system, template_id: template.dungeon_id,
                    name_id: template.name_id, description_id: template.description_id,
                    content_version: policy.version.clone(), reward_version: policy.reward_version.clone(),
                    development_impact: policy.development_impact, anarchy_impact: policy.anarchy_impact,
                    infomorph_bonus: policy.infomorph_bonus,
                    generation_ordinal: first_ordinal + ordinal as i64,
                    generated_at: expires_at - policy.expiry_seconds * FILETIME_SECOND, expires_at,
                    started_at: None, completed_at: None, status: "offered".into(),
                    development_delta: 0, anarchy_delta: 0, infomorph_delta: 0 };
                assert!(activities::insert(tx, &offer).await?);
                offers.push(offer);
            }
            Ok::<_, infinity_storage::Error>((den, offers))
        })
    }, |value, ()| async { Ok(value) }).await.unwrap();
    assert!(f.resources.world.with(system, |_| ()).await.is_none(), "complete historical initial world precedes actor load");
    crate::services::skyhooks::recovery::restore(&f.resources.db, &f.resources.sde, &f.resources.world).await.unwrap();
    service::recovery::recover_all(&f.resources.db, &f.resources.sde, &f.resources.world).await.unwrap();
    World { site, den, hub: hubs[0].0, offers }
}

pub(super) fn uuid(row: &activities::Row) -> service::activities::Uuid {
    infinity_content::uuid_text::parse(&row.id, infinity_content::uuid_text::Case::Lowercase).unwrap()
}

pub(super) fn request(method: &str, den: Option<i64>, id: Option<&[u8]>) -> prost_reflect::DynamicMessage {
    use crate::gateway::message;
    use prost_reflect::{ReflectMessage, Value as PV};
    let mut request = message::named(&format!("eve_public.sovereignty.mercenaryden.activity.api.{method}Request")).unwrap();
    if let Some(den) = den { message::sequential(&mut request, "mercenary_den", den.try_into().unwrap()).unwrap(); }
    if let Some(id) = id {
        let mut child = message::child(&request.descriptor(), "id").unwrap();
        message::set(&mut child, "uuid", PV::Bytes(id.to_vec().into())).unwrap();
        message::nested(&mut request, "id", child).unwrap();
    }
    request
}

pub(super) async fn activity_expected(f: &Fixture, row: &activities::Row) -> Value {
    let seconds = infinity_core::time::unix_seconds_from_filetime(row.expires_at);
    let iso: String = f.resources.db.query_one(
        "SELECT to_char(to_timestamp($1::bigint::double precision) AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS') AS iso",
        &[&seconds]).await.unwrap().get("iso");
    json!({"id": row.id, "den_id": row.den_id, "template_name_id": row.name_id,
        "template_description_id": row.description_id, "dungeon_id": row.template_id,
        "is_started": row.started_at.is_some(), "expiry": iso, "solar_system_id": row.system_id,
        "development_impact": row.development_impact, "anarchy_impact": row.anarchy_impact,
        "infomorph_bonus": row.infomorph_bonus})
}

pub(super) fn gateway(f: &Fixture) -> std::sync::Arc<crate::gateway::Gateway> {
    crate::gateway::Gateway::new(f.resources.db.clone(), f.resources.world.clone(),
        std::sync::Arc::new(infinity_config::Config::default()))
}

/// Production Start owns instance creation; no initial fixture pre-starts it.
pub(super) async fn start(f:&Fixture, client:&crate::client::Client, offer:&activities::Row,
    capture:&mut super::super::mto_capture::Capture, events:&mut super::events::Events) -> instances::Instance {
    let id=uuid(offer);
    assert!(instances::get(&f.resources.db,&offer.id).await.unwrap().is_none());
    assert_eq!(activities::get(&f.resources.db,&offer.id).await.unwrap().unwrap().status,"offered");
    let mut started=offer.clone();started.started_at=Some(filetime_now());started.status="started".into();
    let expected=activity_expected(f,&started).await;
    events.notice("Started",&id,json!({"activity":expected}));
    capture.response(&gateway(f),request("Start",None,Some(&id)),client.login.user_id,
        client.session.int("charid").unwrap(),"real-start",200,expected).await;
    let instance=instances::get(&f.resources.db,&offer.id).await.unwrap().unwrap();
    assert_eq!(instance.activity_id,offer.id);
    assert_eq!(instance.expires_at,offer.expires_at,"real Start never extends the offered deadline");
    assert!(instance.active_rooms.is_empty()&&instance.entered_at.is_none()&&instance.terminal.is_none());
    let row=activities::get(&f.resources.db,&offer.id).await.unwrap().unwrap();
    assert_eq!(row.status,"started");assert!(row.started_at.is_some());
    instance
}

pub(super) async fn omega(f: &Fixture) {
    let grade = infinity_storage::dao::accounts::subscriptions::by_user(&f.resources.db, f.ids.account).await.unwrap();
    assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&f.resources.db, f.ids.account,
        infinity_service::subscriptions::OMEGA, None, None, grade.revision).await.unwrap());
}
