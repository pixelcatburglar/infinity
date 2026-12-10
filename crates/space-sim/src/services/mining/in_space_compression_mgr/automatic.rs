//! Explicit auto-compression preference requests and their one-time stock conversion.
//! Mirrors the module-button SetAutoCompressionEnabled RPC. Existing stack custody,
//! hold capacity, reservations and soul bindings stay in the business transaction;
//! no timer, poller or recurring transaction is installed.
use super::*;

pub(super) async fn set(c: &mut Client, module: i64, enabled: bool) -> CallResult {
    let context = Context { character: c.session.int("charid").unwrap_or(0), ship: c.session.int("shipid").unwrap_or(0), system: c.session.int("solarsystemid").unwrap_or(0) };
    if context.character <= 0 || context.ship <= 0 || context.system <= 0 || c.session.int("stationid").is_some() {
        return Err(notify_error(msg::COMPRESSION_CONTEXT));
    }
    let (character, ship, system) = (context.character, context.ship, context.system);
    let sde = c.sde.clone();
    let supported = c.world.with(system, move |s| {
        if !s.valid_auto_compression_module(character, ship, module) { return None; }
        let supported: Vec<_> = if enabled && s.compressor_module_active(ship, module) {
            sde.compression.pairs().filter_map(|(ty, _)| s.compressor_module_supports(ship, module, ty, &sde).then_some(ty)).collect()
        } else { Vec::new() };
        Some(supported)
    }).await.flatten().ok_or_else(|| notify_error(msg::COMPRESSION_AUTO_MODULE))?;
    let armed = if supported.is_empty() { Vec::new() } else {
        crate::services::combat::loaded::LoadedHolds::arm(
            &c.world, &[(context.system, context.ship)], notify_error(msg::COMPRESSION_ITEM),
        ).await?
    };
    let _ship = c.world.lock_ship(context.ship).await;
    if !supported.is_empty() { convert_stock(c, &context, supported, armed).await?; }
    // Publish the preference only after the one-time stock transaction succeeds.
    // The physical ship gate excludes fitting and membership custody changes.
    let applied = c.world.with(system, move |s| s.set_auto_compression(character, ship, module, enabled)).await.unwrap_or(false);
    if !applied { return Err(notify_error(msg::COMPRESSION_AUTO_MODULE)); }
    Ok(Value::None)
}

async fn convert_stock(c: &mut Client, context: &Context, supported: Vec<i32>, armed: Vec<crate::services::combat::loaded::EngagedShip>) -> CallResult {
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(msg::COMPRESSION_ITEM)).await?;
    let finish_db = c.db.clone();
    let finish_world = c.world.clone();
    let result = async {
        let mut sources = load_items(&c.db, &c.sde, ItemQuery::Location(context.ship)).await.map_err(db_err)?;
        holds.project_items(&mut sources);
        sources.retain(|source| eligible(context, source) && supported.contains(&source.type_id));
        sources.sort_unstable_by_key(|source| source.item_id);
        if sources.is_empty() { return Ok(Value::None); }
        let identity = infinity_service::identity::Identity { system_id: Some(context.system), ..infinity_service::identity::Identity::from_session(&c.session) };
        let endpoints: Vec<_> = sources.iter().map(|source| inventory::reachability::Endpoint { location: source.location_id, flag: source.flag_id }).collect();
        let reach = inventory::reachability::Reachability::capture(&identity, &c.db, &c.world, Some(context.system), &endpoints).await?;
        let audience = inventory::notifications::Audience::capture(&identity, &c.db, &c.world, Some(context.system), &endpoints).await?;
        let settle = holds.settlement();
        let db = c.db.clone();
        let sde = c.sde.clone();
        let context = context.clone();
        holds.may_execute();
        db.transaction(move |tx, outbox: &mut Outbox| {
            let (sources, sde, context, settle, identity, reach, audience) = (sources.clone(), sde.clone(), context.clone(), settle.clone(), identity.clone(), reach.clone(), audience.clone());
            Box::pin(async move {
                settle.lock_roots_in(tx).await?;
                settle.settle_in(tx, outbox).await?;
                let ids: Vec<_> = sources.iter().map(|source| source.item_id).chain(std::iter::once(context.ship)).collect();
                if !infinity_storage::dao::items::reservations::reserved(tx, &ids).await.map_err(db_err)?.is_empty() {
                    return Err(notify_error(msg::COMPRESSION_RESERVED));
                }
                let bindings = dao::items::soul_bound::bindings(tx, &ids).await.map_err(db_err)?;
                let viewers = audience.resolve(tx, &sde).await?;
                for source in &sources {
                    let binding = bindings.get(&source.item_id).copied();
                    if binding.is_some_and(|owner| owner != source.owner_id) { return Err(notify_error(infinity_core::messages::soul_bound::TRANSFER_FORBIDDEN)); }
                    let container = inventory::access::Container::Item(context.ship);
                    let (destination, _, _) = inventory::movement::authority::authorize_move(tx, &sde, &identity, &reach, source, Some(source.location_id), &container, Some(source.flag_id), false, None).await?
                        .ok_or_else(|| notify_error(msg::COMPRESSION_ITEM))?;
                    if destination.item_owner != source.owner_id || destination.capacity_owner != context.character { return Err(notify_error(msg::COMPRESSION_ITEM)); }
                    let locks = inventory::hold_storage::check_destination(tx, &sde, context.character, context.ship, source.flag_id,
                        &[inventory::hold_storage::Addition { type_id: output_type(&sde, source.type_id)?, singleton: false, quantity: source.quantity }],
                        inventory::hold_storage::Replaced { items: &[source.item_id], reloads: &[] }, inventory::hold_storage::CapacitySource::Current).await?
                        .ok_or_else(|| notify_error(msg::COMPRESSION_ITEM))?;
                    let receipt = convert_stack_in(tx, &sde, outbox, source, &destination, source.quantity, binding, &locks).await?;
                    let gone = Item { location_id: LOCATION_JUNKYARD, ..source.clone() };
                    viewers.item_change(outbox, source, &gone, vec![(IX_LOCATION_ID, Value::Int(source.location_id))], context.character);
                    for row in receipt.rows() {
                        let previous = row.old_quantity.map_or_else(|| Item { location_id: LOCATION_JUNKYARD, ..row.item.clone() }, |old| Item { quantity: old, ..row.item.clone() });
                        let change = row.old_quantity.map_or((IX_LOCATION_ID, Value::Int(0)), |old| (IX_STACK_SIZE, Value::Int(old)));
                        viewers.item_change(outbox, &previous, &row.item, vec![change], context.character);
                    }
                }
                settle.refresh_cargo_on_commit(outbox);
                Ok(Value::None)
            })
        }, |value, outbox| async move { dispatch_client(value, outbox, c) }).await
    }.await;
    holds.finish(&finish_db, &finish_world, result, &[]).await
}
