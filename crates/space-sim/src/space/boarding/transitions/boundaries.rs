//! Dock and transfer checkpoint settlements owned by `World`. Each entry
//! defers its committed transition onto the source system actor, then runs the
//! database transaction, publication and reconciliation from that boundary.
//! Only an accepted stargate departure carries its gate ID through settlement;
//! other shared transfers cannot publish a stargate fact.

use super::*;

impl World {
    pub(crate) async fn checkpoint_dock(&self, db: Db, character: i64, ship: i64, source_system: i64,
        destination: station::Destination,
        transition: CombatTransition, market: infinity_economy::market::economy_lock::Guard,
        gate: tokio::sync::OwnedMutexGuard<()>, admission: crate::space::containment::ActorAdmission) -> Result<Item, CallError> {
        if crate::services::abyssal::access::reserved(self.sde(), source_system) {
            return Err(crate::services::abyssal::refusal(crate::services::abyssal::INVALID));
        }
        let world = transition.world().ok_or_else(|| CallError::Internal(anyhow::anyhow!("system world stopped")))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let identity = infinity_service::identity::Identity { char_id: character,
            ship_id: Some(ship), corp_id: 0, station_id: None, system_id: Some(source_system) };
        // Under the already-held source gate: resolve older bounty receipts,
        // then capture this character's dirty pool rows from the real actor.
        let bounties = if character == 0 { None } else {
            for receipt in self.with(source_system, move |s| s.bounty_pending_receipts(Some(character))).await.unwrap_or_default() {
                if let Ok(outcome) = crate::services::bounty::npc::resolve_receipt(&db, &receipt).await {
                    let _ = receipt.settle(&world, outcome).await;
                }
            }
            self.with(source_system, move |s| s.capture_npc_bounties(Some(character))).await
                .unwrap_or(Ok(None)).ok().flatten()
        };
        let plan = Arc::new(DockSettlement {
            world: Arc::downgrade(&world), db, character, ship, source_system, destination,
            token: transition.entries[0].0, generation: transition.entries[0].1.generation,
            facts: transition.facts.clone(), bounties,
            expected: self.online_session(character), receipt: Mutex::new(Some(tx)),
            admission,
        });
        let submitted = self.with(source_system, move |s| s.defer_condition_transition(transition, move |mut transition| async move {
            let snapshot = transition.entries[0].1.clone();
            // The guard arms before the transaction may execute; from then an
            // undelivered disposition invalidates instead of rolling back.
            let mut loaded = transition.held_loaded.take();
            if let Some(hold) = loaded.as_mut() { hold.may_execute(); }
            let result: Result<Option<Item>, CallError> = plan.db.transaction(
                |tx, outbox: &mut crate::db::outbox::Outbox| {
                    let snapshot = snapshot.clone();
                    let facts = plan.facts.clone();
                    let sde = world.sde().clone();
                    let plan = plan.clone();
                    Box::pin(async move {
                        // lock_hull locks the source character row and the hull
                        // at the space source; it keeps the anonymous headless
                        // branch without any character access.
                        let hull = station::lock_hull(tx, &sde, &identity, None).await?;
                        if character != 0 && !infinity_storage::dao::combat::victim_current(tx, character, ship, source_system).await.map_err(infinity_service::call::db_err)? {
                            return Err(CallError::Internal(anyhow::anyhow!("ship is no longer available for docking")));
                        }
                        let written = crate::services::combat::checkpoint_conditions_in(tx, outbox, source_system, std::slice::from_ref(&snapshot), facts.as_deref()).await?;
                        if snapshot.revision != snapshot.saved_revision && !written.saved(ship) {
                            return Err(CallError::Internal(anyhow::anyhow!("ship condition was not checkpointed")));
                        }
                        if let Some(bounties) = &plan.bounties {
                            bounties.write_in(tx).await?;
                        }
                        let committed = station::persist(tx, &identity, hull, destination).await?;
                        if character != 0 {
                            outbox.event(crate::lua::events::GameEvent::Docked { char_id: character, ship_id: ship, station_id: destination.station_id, system_id: destination.system_id });
                        }
                        Ok((written, committed))
                    })
                }, |committed, outbox| {
                    let plan = &plan;
                    let world = &world;
                    async move {
                    if let Some(bounties) = &plan.bounties {
                        let _ = bounties.acknowledge(world).await;
                    }
                    let (written, hull) = committed;
                    acknowledge_facts(world, source_system, plan.facts.clone(), written).await;
                    let published = plan.publish(&world).await;
                    crate::db::outbox::dispatch_world(published.then_some(hull), outbox, world)
                    }
                },
            ).await;
            if let Ok(Some(hull)) = result {
                if let Some(hold) = loaded.take() {
                    crate::services::combat::loaded::commit_disposition(&world, source_system, hold).await;
                }
                drop(gate);
                transition.release_ship_guards();
                drop(market);
                if character != 0 {
                    if let Err(error) = crate::services::corps::pending_kicks::trigger(&plan.db, &world, character).await {
                        tracing::warn!(target: "infinity_server::space::system::boarding::transitions::boundaries", ?error, character, "completed dock pending kick failed");
                    }
                }
                plan.complete_receipt(Ok(hull));
                return;
            }
            if let Some(hold) = loaded.take() {
                crate::services::combat::loaded::unknown_disposition(&plan.db, &world, source_system, hold).await;
            }
            let callback = plan.callback();
            let (token, generation) = (plan.token, plan.generation);
            let pending = world.with(source_system, move |s| s.mark_pending_transition(ship, token, generation, callback)).await.unwrap_or(false);
            drop(gate);
            transition.release_ship_guards();
            drop(market);
            if pending { plan.reconcile().await; }
            else if plan.admission.check().is_err() { plan.complete_receipt(Err(CallError::Internal(anyhow::anyhow!(crate::space::containment::ActorRetiring)))); }
            else { plan.complete_receipt(Err(CallError::Internal(anyhow::anyhow!("system actor stopped during dock settlement")))); }
        })).await.unwrap_or(false);
        if !submitted { return Err(CallError::Internal(anyhow::anyhow!("system worker unavailable"))); }
        rx.await.map_err(|_| CallError::Internal(anyhow::anyhow!("dock worker unavailable")))?
    }
    pub(crate) async fn checkpoint_transfer(&self, db: Db, character: i64, ship: i64, source: i64, dest: i64,
        position: infinity_core::vector::V3, ancestry: (i64, i64), prepared: PreparedShip, cloak_until: Option<i64>,
        transition: CombatTransition, market: Option<infinity_economy::market::economy_lock::Guard>,
        gates: Vec<tokio::sync::OwnedMutexGuard<()>>, admission: (crate::space::containment::ActorAdmission, Option<crate::space::containment::ActorAdmission>),
        jump_cost: Option<crate::services::ship::jump_drive::Cost>,
        wormhole: Option<crate::services::exploration::sites::WormholeTransit>, source_gate: Option<i64>,
        abyssal: Option<crate::services::abyssal::transfer::Intent>) -> Result<(), CallError> {
        if abyssal.is_none() && (crate::services::abyssal::access::reserved(self.sde(), source)
            || crate::services::abyssal::access::reserved(self.sde(), dest)) {
            return Err(crate::services::abyssal::refusal(crate::services::abyssal::INVALID));
        }
        let world = transition.world().ok_or_else(|| CallError::Internal(anyhow::anyhow!("system world stopped")))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        // Under the already-held source gate: resolve older bounty receipts,
        // then capture this character's dirty source-bucket rows from the
        // real actor; a transfer writes only source rows.
        let bounties = if character == 0 { None } else {
            for receipt in self.with(source, move |s| s.bounty_pending_receipts(Some(character))).await.unwrap_or_default() {
                if let Ok(outcome) = crate::services::bounty::npc::resolve_receipt(&db, &receipt).await {
                    let _ = receipt.settle(&world, outcome).await;
                }
            }
            self.with(source, move |s| s.capture_npc_bounties(Some(character))).await
                .unwrap_or(Ok(None)).ok().flatten()
        };
        let sender = jump_cost.as_ref().map(|cost| cost.sender.clone());
        let plan = Arc::new(TransferSettlement {
            world: Arc::downgrade(&world), db, character, ship, source, dest,
            original: prepared.ball.clone(), position, prior_position: Mutex::new(None),
            token: transition.entries[0].0, generation: transition.entries[0].1.generation,
            snapshot: { let mut snapshot = transition.entries[0].1.clone(); snapshot.loaded.clear(); snapshot },
            expected: self.online_session(character),
            facts: transition.facts.clone(), bounties,
            scope: transition.scopes.iter().find(|(owner, _)| *owner == character).map(|(_, scope)| *scope),
            direct_jump: jump_cost.is_some() || wormhole.is_some() || abyssal.is_some(),
            abyssal: abyssal.clone(),
            cloak_until, receipt: Mutex::new(Some(tx)), admission,
        });
        let submitted = self.with(source, move |s| s.defer_condition_transition(transition, move |mut transition| async move {
            // The settlement keeps no long-term loaded batch: this attempt's
            // snapshot carries the transient capture the transaction settles.
            let snapshot = transition.entries[0].1.clone();
            let settled_loaded = snapshot.loaded.clone();
            let mut loaded = transition.held_loaded.take();
            let prior = infinity_storage::dao::characters::selection::space_ship(&plan.db, character).await;
            let prior = match prior {
                Ok(Some(row)) if row.item_id == ship => row.x.zip(row.y).zip(row.z).map(|((x, y), z)| [x, y, z]),
                _ => None,
            };
            // Early exits release the never-written capture but keep the dirty
            // bucket for the next checkpoint.
            if prior.is_none() {
                let (token, generation) = (plan.token, plan.generation);
                world.with(source, move |s| s.cancel_combat_transition(ship, token, generation)).await;
                if let Some(bounty_receipt) = &plan.bounties {
                    let _ = bounty_receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                }
                plan.complete_receipt(Err(CallError::Internal(anyhow::anyhow!("ship position unavailable before transfer"))));
                return;
            }
            *infinity_core::poison::lock_or_exit(plan.prior_position.lock()) = prior;
            let occurrence = if cloak_until.is_some() {
                match infinity_storage::dao::map_telemetry::next_occurrence(&plan.db).await {
                    Ok(id) => Some((id, infinity_core::time::filetime_now())),
                    Err(error) => {
                        let (token, generation) = (plan.token, plan.generation);
                        world.with(source, move |s| s.cancel_combat_transition(ship, token, generation)).await;
                        if let Some(bounty_receipt) = &plan.bounties {
                            let _ = bounty_receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                        }
                        plan.complete_receipt(Err(infinity_service::call::db_err(error)));
                        return;
                    }
                }
            } else { None };
            let payment = if let Some(cost) = &jump_cost {
                let target = cost.target.clone();
                if world.with(dest, move |s| target.resolve(s, character)).await.flatten().is_none() {
                    let (token, generation) = (plan.token, plan.generation);
                    world.with(source, move |s| s.cancel_combat_transition(ship, token, generation)).await;
                    if let Some(receipt) = &plan.bounties {
                        let _ = receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                    }
                    plan.complete_receipt(Err(infinity_service::call::notify_error(infinity_core::messages::ship::JUMP_SOURCE_UNAVAILABLE)));
                    return;
                }
                let (token, generation, capacity, tau, amount) = (plan.token, plan.generation, cost.capacity, cost.tau, cost.capacitor);
                let payment = world.with(source, move |s| crate::services::combat::groups_health::jump_drive::debit(s, ship, generation, token, capacity, tau, amount)).await.flatten();
                if payment.is_none() {
                    world.with(source, move |s| s.cancel_combat_transition(ship, token, generation)).await;
                    if let Some(receipt) = &plan.bounties {
                        let _ = receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                    }
                    plan.complete_receipt(Err(infinity_service::call::notify_error(infinity_core::messages::ship::JUMP_CAPACITOR)));
                    return;
                }
                payment
            } else { None };
            if let Some(hold) = loaded.as_mut() { hold.may_execute(); }
            let result: Result<bool, CallError> = plan.db.transaction(
                |tx, outbox: &mut crate::db::outbox::Outbox| {
                    let snapshot = snapshot.clone();
                    let facts = plan.facts.clone();
                    let plan = plan.clone();
                    let jump_cost = jump_cost.clone();
                    let wormhole = wormhole.clone();
                    let abyssal = abyssal.clone();
                    let sde = world.sde().clone();
                    Box::pin(async move {
                        infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(infinity_service::call::db_err)?;
                        if !infinity_storage::dao::items::ship::lock_reload_ship(tx, ship).await.map_err(infinity_service::call::db_err)?
                            || !infinity_storage::dao::combat::victim_current(tx, character, ship, source).await.map_err(infinity_service::call::db_err)? {
                            return Err(CallError::Internal(anyhow::anyhow!("ship is no longer available for transfer")));
                        }
                        let written = crate::services::combat::checkpoint_conditions_in(tx, outbox, source, std::slice::from_ref(&snapshot), facts.as_deref()).await?;
                        if snapshot.revision != snapshot.saved_revision && !written.saved(ship) {
                            return Err(CallError::Internal(anyhow::anyhow!("ship condition was not checkpointed")));
                        }
                        let cargo = if let Some(cost) = &jump_cost {
                            Some(cost.spend(tx, outbox, &sde, character, ship).await?)
                        } else { None };
                        let wormhole_id = wormhole.as_ref().map(|transit| transit.site_id());
                        let wormhole = match &wormhole {
                            Some(transit) => Some(transit.write(tx).await?),
                            None => None,
                        };
                        infinity_storage::dao::characters::clones::end_recloner_arrival(tx, character, ship).await.map_err(infinity_service::call::db_err)?;
                        infinity_storage::dao::items::ship::position(tx, ship, dest, position).await.map_err(infinity_service::call::db_err)?;
                        if let Some(bounties) = &plan.bounties {
                            bounties.write_in(tx).await?;
                        }
                        if source != dest {
                            infinity_storage::dao::characters::ship::location(tx, character, dest, ancestry.0, ancestry.1).await.map_err(infinity_service::call::db_err)?;
                        }
                        if let Some(intent) = &abyssal { intent.write_in(tx, outbox).await?; }
                        if let Some((occurrence, now)) = occurrence {
                            if infinity_storage::dao::map_telemetry::append(tx, infinity_storage::dao::map_telemetry::EventSource::JumpOccurrence, occurrence, dest, now, infinity_storage::dao::map_telemetry::EventKind::Jump).await.map_err(infinity_service::call::db_err)? {
                                infinity_storage::dao::map_telemetry::record_visit(tx, character, dest, now).await.map_err(infinity_service::call::db_err)?;
                            }
                            outbox.event_from(crate::db::outbox::SourceKey::new("Jumped", occurrence),
                                crate::lua::events::GameEvent::Jumped { char_id: character, ship_id: ship, from_system_id: source, to_system_id: dest });
                            // Jumped also serves non-gate transfers. Preserve that
                            // contract while publishing exact legacy travel sources.
                            if let Some(wormhole_id) = wormhole_id {
                                outbox.event_from(crate::db::outbox::SourceKey::new("WormholeEntered", occurrence),
                                    crate::lua::events::GameEvent::WormholeEntered {
                                        char_id: character, ship_id: ship, wormhole_id,
                                        from_system_id: source, to_system_id: dest, occurred_at: now,
                                    });
                            } else if let Some(gate_id) = source_gate {
                                outbox.event_from(crate::db::outbox::SourceKey::new("StargateJumped", occurrence),
                                    crate::lua::events::GameEvent::StargateJumped {
                                        char_id: character, ship_id: ship, gate_id: Some(gate_id),
                                        from_system_id: source, to_system_id: dest, occurred_at: now,
                                    });
                            }
                        }
                        Ok((written, cargo, wormhole))
                    })
                }, |(written, cargo, committed_wormhole), outbox| {
                    let plan = &plan;
                    let world = &world;
                    let settled_loaded = settled_loaded.clone();
                    let sender = sender.as_ref();
                    let wormhole = wormhole.as_ref();
                    async move {
                    if let Some(bounties) = &plan.bounties { let _ = bounties.acknowledge(world).await; }
                    if let (Some(transit), Some(committed)) = (wormhole, committed_wormhole) {
                        transit.publish(world, committed).await;
                    }
                    acknowledge_facts(world, source, plan.facts.clone(), written.clone()).await;
                    let mut snapshot = plan.snapshot.clone();
                    if written.saved(ship) { snapshot.saved_revision = snapshot.revision; }
                    if let Some(cargo) = cargo { snapshot.cargo_view = cargo; }
                    // A known commit publishes exactly the batch this save
                    // wrote; nothing older is replayed onto the new record.
                    let published = plan.publish(&world, prepared, snapshot, settled_loaded).await;
                    crate::db::outbox::dispatch_sender(published, outbox, world, sender)
                    }
                },
            ).await;
            if matches!(result, Ok(true)) {
                if let Some(hold) = loaded.take() {
                    crate::services::combat::loaded::commit_disposition(&world, source, hold).await;
                }
                plan.complete_receipt(Ok(()));
                return;
            }
            if let Err(error) = result {
                if plan.direct_jump {
                    let (token, generation) = (plan.token, plan.generation);
                    world.with(source, move |s| {
                        if let Some(payment) = payment { payment.rollback(s, ship, generation, token); }
                        s.cancel_combat_transition(ship, token, generation)
                    }).await;
                    if let Some(mut hold) = loaded.take() {
                        // The transaction rolled back: preserve the source's
                        // dirty loaded absolutes rather than reseeding old rows.
                        hold.in_flight = false;
                        drop(hold);
                    }
                    if let Some(receipt) = &plan.bounties {
                        let _ = receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                    }
                    plan.complete_receipt(Err(error));
                    return;
                }
            }
            if let Some(hold) = loaded.take() {
                crate::services::combat::loaded::unknown_disposition(&plan.db, &world, source, hold).await;
            }
            let callback = plan.callback();
            let (token, generation) = (plan.token, plan.generation);
            let pending = world.with(source, move |s| s.mark_pending_transition(ship, token, generation, callback)).await.unwrap_or(false);
            drop(gates);
            transition.release_ship_guards();
            drop(market);
            if pending { plan.reconcile().await; }
            else if plan.admission.0.check().is_err() || plan.admission.1.as_ref().is_some_and(|admission| admission.check().is_err()) {
                plan.complete_receipt(Err(CallError::Internal(anyhow::anyhow!(crate::space::containment::ActorRetiring))));
            }
            else { plan.complete_receipt(Err(CallError::Internal(anyhow::anyhow!("system actor stopped during transfer settlement")))); }
        })).await.unwrap_or(false);
        if !submitted { return Err(CallError::Internal(anyhow::anyhow!("system worker unavailable"))); }
        rx.await.map_err(|_| CallError::Internal(anyhow::anyhow!("ship transfer worker unavailable")))?
    }

    /// The provider stays in this actor; only the first captured hull departs.
    /// Both captures and the provider's fuel bill share the transfer transaction.
    pub(crate) async fn checkpoint_bridge(&self, db: Db, character: i64, ship: i64, source: i64, dest: i64,
        position: infinity_core::vector::V3, ancestry: (i64, i64), prepared: PreparedShip, cloak_until: i64,
        transition: CombatTransition, market: infinity_economy::market::economy_lock::Guard,
        gates: Vec<tokio::sync::OwnedMutexGuard<()>>,
        admission: (crate::space::containment::ActorAdmission, Option<crate::space::containment::ActorAdmission>),
        cost: crate::services::ship::bridges::Cost) -> Result<(), CallError> {
        if crate::services::abyssal::access::reserved(self.sde(), source)
            || crate::services::abyssal::access::reserved(self.sde(), dest) {
            return Err(crate::services::abyssal::refusal(crate::services::abyssal::INVALID));
        }
        if !prepared.valid_transfer(&transition.entries[0].1) {
            return Err(infinity_service::call::notify_error(infinity_core::messages::ship::JUMP_SOURCE_UNAVAILABLE));
        }
        let world = transition.world().ok_or_else(|| CallError::Internal(anyhow::anyhow!("system world stopped")))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let bounties = {
            for receipt in self.with(source, move |s| s.bounty_pending_receipts(Some(character))).await.unwrap_or_default() {
                let outcome = crate::services::bounty::npc::resolve_receipt(&db, &receipt).await?;
                receipt.settle(&world, outcome).await?;
            }
            self.with(source, move |s| s.capture_npc_bounties(Some(character))).await
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("source actor stopped")))??
        };
        let plan = Arc::new(TransferSettlement {
            world: Arc::downgrade(&world), db, character, ship, source, dest,
            original: prepared.ball.clone(), position, prior_position: Mutex::new(None),
            token: transition.entries[0].0, generation: transition.entries[0].1.generation,
            snapshot: { let mut snapshot = transition.entries[0].1.clone(); snapshot.loaded.clear(); snapshot },
            expected: self.online_session(character), facts: transition.facts.clone(), bounties,
            scope: transition.scopes.iter().find(|(owner, _)| *owner == character).map(|(_, scope)| *scope),
            direct_jump: true, cloak_until: Some(cloak_until), receipt: Mutex::new(Some(tx)), admission,
            abyssal: None,
        });
        let submitted = self.with(source, move |s| s.defer_condition_transition(transition, move |mut transition| async move {
            let mut loaded = transition.held_loaded.take();
            let snapshots: Vec<_> = transition.entries.iter().map(|(_, state)| state.clone()).collect();
            let settled = snapshots[0].loaded.clone();
            let provider = cost.binding.provider;
            let provider_ship = cost.binding.ship;
            let target = cost.binding.target.clone();
            let binding = cost.binding.clone();
            let valid_source = world.with(source, move |s| crate::services::effects::bridge::running(s, &binding)).await.unwrap_or(false);
            let valid_target = world.with(dest, move |s| target.resolve(s, character)).await.flatten().is_some();
            let result = if valid_source && valid_target {
                if let Some(hold) = loaded.as_mut() { hold.may_execute(); }
                plan.db.transaction(
                    |tx, outbox: &mut crate::db::outbox::Outbox| {
                        let plan = plan.clone();
                        let snapshots = snapshots.clone();
                        let cost = cost.clone();
                        let sde = world.sde().clone();
                        Box::pin(async move {
                            let mut characters = [character, provider];
                            characters.sort_unstable();
                            for id in characters { infinity_storage::dao::characters::selection::lock_character(tx, id).await.map_err(infinity_service::call::db_err)?; }
                            let mut ships = [ship, provider_ship];
                            ships.sort_unstable();
                            for id in ships {
                                if !infinity_storage::dao::items::ship::lock_reload_ship(tx, id).await.map_err(infinity_service::call::db_err)? {
                                    return Err(infinity_service::call::notify_error(infinity_core::messages::ship::JUMP_SOURCE_UNAVAILABLE));
                                }
                            }
                            for (owner, hull) in [(character, ship), (provider, provider_ship)] {
                                if !infinity_storage::dao::combat::victim_current(tx, owner, hull, source).await.map_err(infinity_service::call::db_err)? {
                                    return Err(infinity_service::call::notify_error(infinity_core::messages::ship::JUMP_SOURCE_UNAVAILABLE));
                                }
                            }
                            let written = crate::services::combat::checkpoint_conditions_in(tx, outbox, source, &snapshots, plan.facts.as_deref()).await?;
                            for state in &snapshots {
                                if state.revision != state.saved_revision && !written.saved(state.item_id) {
                                    return Err(CallError::Internal(anyhow::anyhow!("bridge condition was not checkpointed")));
                                }
                            }
                            let cargo = cost.spend(tx, outbox, &sde, character).await?;
                            infinity_storage::dao::characters::clones::end_recloner_arrival(tx, character, ship).await.map_err(infinity_service::call::db_err)?;
                            infinity_storage::dao::items::ship::position(tx, ship, dest, position).await.map_err(infinity_service::call::db_err)?;
                            infinity_storage::dao::characters::ship::location(tx, character, dest, ancestry.0, ancestry.1).await.map_err(infinity_service::call::db_err)?;
                            if let Some(bounties) = &plan.bounties { bounties.write_in(tx).await?; }
                            Ok((written, cargo))
                        })
                    },
                    |(written, cargo), outbox| {
                        let world = &world;
                        let plan = &plan;
                        let settled = settled.clone();
                        let provider_snapshot = snapshots[1].clone();
                        let provider_token = transition.entries[1].0;
                        async move {
                            if let Some(bounties) = &plan.bounties { let _ = bounties.acknowledge(world).await; }
                            acknowledge_facts(world, source, plan.facts.clone(), written.clone()).await;
                            let provider_written = written.saved(provider_ship);
                            let provider_published = world.with(source, move |s| {
                                let generation = provider_snapshot.generation;
                                if s.combat_membership_generation(provider_ship) != Some(generation)
                                    || !s.cancel_combat_transition(provider_ship, provider_token, generation) { return false; }
                                if provider_written { s.acknowledge_condition(provider_ship, generation, provider_snapshot.revision); }
                                clear_committed_loaded(s, &provider_snapshot);
                                if let Some(record) = s.actor_combat.get_mut(&provider_ship) {
                                    record.fit.cycle_cargo.restore(cargo);
                                }
                                true
                            }).await.unwrap_or(false);
                            let mut snapshot = plan.snapshot.clone();
                            if written.saved(ship) { snapshot.saved_revision = snapshot.revision; }
                            let published = provider_published && plan.publish(world, prepared, snapshot, settled).await;
                            crate::db::outbox::dispatch_sender(published, outbox, world, None)
                        }
                    },
                ).await
            } else {
                Err(infinity_service::call::notify_error(infinity_core::messages::ship::JUMP_SOURCE_UNAVAILABLE))
            };
            match result {
                Ok(true) => {
                    if let Some(hold) = loaded.take() { crate::services::combat::loaded::commit_disposition(&world, source, hold).await; }
                    plan.complete_receipt(Ok(()));
                }
                Ok(false) => {
                    drop(gates);
                    transition.release_ship_guards();
                    drop(market);
                    infinity_core::poison::fatal("committed bridge publication failed", std::panic::Location::caller(), Some((source, Some(character))));
                }
                Err(error) => {
                    let entries: Vec<_> = transition.entries.iter().map(|(token, state)| (state.item_id, *token, state.generation)).collect();
                    world.with(source, move |s| {
                        for (id, token, generation) in entries { s.cancel_combat_transition(id, token, generation); }
                    }).await;
                    if let Some(mut hold) = loaded.take() { hold.in_flight = false; drop(hold); }
                    if let Some(receipt) = &plan.bounties {
                        let _ = receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                    }
                    plan.complete_receipt(Err(error));
                }
            }
            drop(gates);
            drop(market);
        })).await.unwrap_or(false);
        if !submitted { return Err(CallError::Internal(anyhow::anyhow!("bridge worker unavailable"))); }
        rx.await.map_err(|_| CallError::Internal(anyhow::anyhow!("bridge worker stopped")))?
    }
}
