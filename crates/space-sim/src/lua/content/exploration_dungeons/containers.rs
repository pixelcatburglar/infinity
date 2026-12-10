//! Admission of keyed container predicates and finite object-level loot policy.
//! Runtime maps these keys using the materializer's persisted singleton order.
use super::*;

fn rewards(chance: f64, choices: &[LootChoice], sde: Option<&infinity_sde::Sde>) -> mlua::Result<()> {
    if !chance.is_finite() || !(0.0..=1.0).contains(&chance)
        || choices.iter().any(|choice| choice.blueprint.is_some_and(|copy|
            copy.runs <= 0 || copy.material_efficiency < 0 || copy.time_efficiency < 0)) {
        return Err(invalid("invalid special rewards"));
    }
    if let Some(sde) = sde {
        for choice in choices {
            let ty = sde.types.get(choice.type_id).ok_or_else(|| invalid(format!("missing reward {}", choice.type_id)))?;
            if (ty.category_id == Some(infinity_core::consts::CATEGORY_BLUEPRINT)) != choice.blueprint.is_some()
                || choice.regions.iter().any(|id| sde.map.region(*id).is_none()) {
                return Err(invalid("reward blueprint state or region reference"));
            }
        }
    }
    Ok(())
}

pub(super) fn validate(site: &Site, sde: Option<&infinity_sde::Sde>) -> mlua::Result<()> {
    rewards(site.special_loot_chance, &site.loot_choices, sde)?;
    for object in site.rooms.iter().flat_map(|room| &room.objects) {
        if let Some(loot) = &object.loot {
            if object.role != ObjectRole::Container { return Err(invalid("non-container loot override")); }
            rewards(loot.special_chance, &loot.choices, sde)?;
        }
    }
    if site.container_failures.is_empty() && !matches!(site.container_policy, ContainerPolicy::ObjectKeys { .. }) { return Ok(()); }
    let mut keys = BTreeSet::new();
    for object in site.rooms.iter().flat_map(|room| &room.objects).filter(|object| object.role == ObjectRole::Container) {
        if !keys.insert(object.id) || object.distribution.as_ref().is_some_and(|distribution| distribution.copies != [1, 1]) {
            return Err(invalid("keyed containers require unique singleton object identities"));
        }
    }
    if keys.iter().any(|key| site.rooms.iter().flat_map(|room| &room.objects).filter(|object| object.id == *key).count() != 1) {
        return Err(invalid("container key is ambiguous across retained objects"));
    }
    if let ContainerPolicy::ObjectKeys { object_ids } = &site.container_policy {
        if object_ids.is_empty() || object_ids.iter().collect::<BTreeSet<_>>().len() != object_ids.len()
            || object_ids.iter().any(|id| !keys.contains(id)) {
            return Err(invalid("container completion references an absent or repeated key"));
        }
    }
    let mut failures = BTreeSet::new();
    for failure in &site.container_failures {
        if !keys.contains(&failure.object_id) || !failures.insert(failure.object_id)
            || failure.destroy_after.is_some_and(|count| count <= 0) {
            return Err(invalid("invalid container failure rule"));
        }
        match &failure.response_wave {
            Some(key) if site.waves.iter().any(|wave| &wave.key == key && wave.trigger == Trigger::ContainerFailed
                && wave.container_object == Some(failure.object_id)) => {}
            None if !failure.clear_response_on_destroy && !failure.block_while_response_alive => {}
            _ => return Err(invalid("invalid container failure response wave")),
        }
    }
    for wave in &site.waves {
        if wave.trigger == Trigger::ContainerFailed {
            if !site.container_failures.iter().any(|failure| failure.response_wave.as_deref() == Some(wave.key.as_str())
                && wave.container_object == Some(failure.object_id)) {
                return Err(invalid("orphaned container failure wave"));
            }
        } else if wave.container_object.is_some() { return Err(invalid("non-failure wave has container identity")); }
    }
    Ok(())
}
