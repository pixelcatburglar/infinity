//! Exact candidate selection and deterministic legal placement for durable Hub
//! site slots. The immutable dungeon package owns objects, ore, NPCs and loot.
//! Security intervals are lower-open/upper-closed, matching published anomaly
//! brackets; the -1 endpoint is included. Mining metadata faction is not a gate.
use super::*;
use crate::lua::content::sov_upgrades::{SiteFamily, SiteSelection};

/// SDE exploration system class for known-space null security.
const NULL_SECURITY_CLASS:i64=9;

/// Server design: bounded geometry search, failing visibly rather than placing
/// a site inside a celestial or another dungeon's occupied envelope.
const PLACEMENT_ATTEMPTS: usize = 64;
/// SplitMix64's published mixing constants; a stable non-security draw stream.
const MIX_INCREMENT: u64 = 0x9e3779b97f4a7c15;
const MIX_FIRST: u64 = 0xbf58476d1ce4e5b9;
const MIX_SECOND: u64 = 0x94d049bb133111eb;
const MIX_SHIFT_FIRST: u32 = 30;
const MIX_SHIFT_SECOND: u32 = 27;
const MIX_SHIFT_FINAL: u32 = 31;
pub(super) struct Draw(u64);
impl Draw {
    pub(super) fn new(clock: &Clock, purpose: &str) -> Self {
        let digest = infinity_core::hash::sha256_hex(format!("{}:{}:{}:{}:{}:{}:{purpose}",
            clock.hub,clock.epoch,clock.type_id,clock.effect_index,clock.slot,clock.ordinal).as_bytes());
        Self(digest.bytes().fold(0u64, |seed, byte| seed.rotate_left(u8::BITS) ^ u64::from(byte)))
    }
    pub(super) fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(MIX_INCREMENT);
        let mut value = self.0;
        value = (value ^ (value >> MIX_SHIFT_FIRST)).wrapping_mul(MIX_FIRST);
        value = (value ^ (value >> MIX_SHIFT_SECOND)).wrapping_mul(MIX_SECOND);
        let fraction = (value ^ (value >> MIX_SHIFT_FINAL)) >> (u64::BITS - f64::MANTISSA_DIGITS);
        fraction as f64 / (1u64 << f64::MANTISSA_DIGITS) as f64
    }
    fn index(&mut self, count: usize) -> usize { ((self.unit() * count as f64) as usize).min(count - 1) }
}
fn band(security: f64, interval: [f64; 2]) -> bool {
    (security > interval[0] || security == -1.0 && interval[0] == -1.0) && security <= interval[1]
}
fn faction(definitions: &crate::lua::content::sov_upgrades::Definitions, info: &SystemInfo) -> i64 {
    if definitions.drone_regions.contains(&info.region) { definitions.drone_faction }
    else { pirate_faction(info.faction, info.region) }
}
pub(super) fn applies(sde: &Sde, definitions: &crate::lua::content::sov_upgrades::Definitions, source: i64, effect: &UpgradeEffect) -> Result<bool, CallError> {
    let UpgradeEffect::Site { family, selection, .. } = effect else { return Ok(false) };
    let info = system_info(sde, source)?;
    if info.class != NULL_SECURITY_CLASS || !band(info.security, selection.security) { return Ok(false); }
    if *family == SiteFamily::Mining { return Ok(true); }
    let local = faction(definitions, &info);
    if selection.faction.is_some_and(|required|required != local) { return Ok(false); }
    Ok(!candidates(sde,definitions,source,*family,&selection.candidates,&selection.candidate_regions)?.is_empty())
}
pub(super) fn effect<'a>(definitions: &'a crate::lua::content::sov_upgrades::Definitions, clock: &Clock) -> Result<&'a UpgradeEffect, CallError> {
    definitions.upgrade(clock.type_id).and_then(|upgrade| upgrade.effects.get(clock.effect_index as usize))
        .filter(|effect| matches!(effect, UpgradeEffect::Site { .. }))
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("retained source site effect missing")))
}
fn destinations(sde: &Sde, source: i64, min: i32, max: i32) -> Vec<i64> {
    if sde.dungeons.systems_of_class(NULL_SECURITY_CLASS).binary_search(&source).is_err() { return Vec::new(); }
    let mut seen = HashSet::from([source]);
    let mut frontier = vec![source];
    let mut result = Vec::new();
    for distance in 0..=max {
        if distance >= min { result.extend(frontier.iter().copied()); }
        let mut next = Vec::new();
        for system in frontier {
            for &neighbor in sde.map.jumps(system) {
                // Detector traversal stays in legal null security known space;
                // an excluded node is never used as a path through to another.
                if seen.insert(neighbor) && sde.dungeons.systems_of_class(NULL_SECURITY_CLASS).binary_search(&neighbor).is_ok()
                    && system_info(sde, neighbor).is_ok_and(|info| info.class == NULL_SECURITY_CLASS && info.security <= 0.0) {
                    next.push(neighbor);
                }
            }
        }
        next.sort_unstable();
        frontier = next;
    }
    result.sort_unstable();
    result
}
fn candidates(sde: &Sde, definitions: &crate::lua::content::sov_upgrades::Definitions, system: i64, family: SiteFamily, ids: &[i64], regions: &std::collections::BTreeMap<i64,Vec<i64>>) -> Result<Vec<i64>, CallError> {
    let info = system_info(sde, system)?;
    let local = faction(definitions, &info);
    let mut result = Vec::new();
    for &id in ids {
        let dungeon = sde.dungeons.get(id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("compiled site dungeon {id} absent")))?;
        if (family == SiteFamily::Mining || dungeon.faction_id == Some(local))
            && regions.get(&id).is_none_or(|allowed|allowed.contains(&info.region)) { result.push(id); }
    }
    Ok(result)
}
fn extent(site: &Site) -> Result<f64, CallError> {
    if site.dungeon_id.is_none() { return Ok(SITE_REPAIR_CLEARANCE); }
    Ok(dungeons::definition(site)?.rooms.iter().map(|room|crate::space::len(std::array::from_fn(|axis|
        room.bounds[0][axis].abs().max(room.bounds[1][axis].abs())))).fold(SITE_REPAIR_CLEARANCE,f64::max))
}
fn position(sde: &Sde, system: i64, selection: &SiteSelection, envelope: f64, occupied: &[Site], draw: &mut Draw) -> Result<V3, CallError> {
    let planets: Vec<_> = sde.map.celestials(system).filter(|row| row.group_id == Some(i64::from(GROUP_PLANET))).collect();
    if planets.is_empty() { return Err(CallError::Internal(anyhow::anyhow!("site destination has no planet"))); }
    let occupied: Vec<_> = occupied.iter().map(|site| Ok((site.pos, extent(site)?))).collect::<Result<_, CallError>>()?;
    for _ in 0..PLACEMENT_ATTEMPTS {
        let planet = planets[draw.index(planets.len())];
        let origin = [planet.x.unwrap_or(0.0),planet.y.unwrap_or(0.0),planet.z.unwrap_or(0.0)];
        let radius = f64::from(sde.celestial_radius(planet));
        let distance = radius + selection.radius_m[0] + draw.unit() * (selection.radius_m[1] - selection.radius_m[0]);
        let z = draw.unit() * 2.0 - 1.0;
        let angle = draw.unit() * std::f64::consts::TAU;
        let equator = (1.0 - z * z).sqrt();
        let point = [origin[0]+distance*equator*angle.cos(), origin[1]+distance*equator*angle.sin(), origin[2]+distance*z];
        let clear = sde.map.celestials(system).all(|row| {
            let center = [row.x.unwrap_or(0.0),row.y.unwrap_or(0.0),row.z.unwrap_or(0.0)];
            dist(point, center) > f64::from(sde.celestial_radius(row)) + envelope + SITE_REPAIR_CLEARANCE
        }) && sde.map.stations().filter(|row| row.solar_system_id == Some(system)).all(|row| {
            let center = [row.x.unwrap_or(0.0),row.y.unwrap_or(0.0),row.z.unwrap_or(0.0)];
            let radius = row.type_id.and_then(|id| i32::try_from(id).ok())
                .and_then(|id| sde.types.get(id)).and_then(|ty| ty.radius).unwrap_or(0.0);
            dist(point, center) > radius + envelope + SITE_REPAIR_CLEARANCE
        }) && occupied.iter().all(|(center, radius)| dist(point, *center) > radius + envelope + SITE_REPAIR_CLEARANCE);
        if clear { return Ok(point); }
    }
    Err(CallError::Internal(anyhow::anyhow!("no collision-clear upgrade site placement")))
}
pub(super) fn select(sde:&Sde, definitions:&crate::lua::content::sov_upgrades::Definitions, source:i64,
    effect:&UpgradeEffect, source_dungeon:Option<i64>, draw:&mut Draw) -> Result<(i64,i64),CallError> {
    let UpgradeEffect::Site { family,selection,min_jumps,max_jumps,.. } = effect else {
        return Err(CallError::Internal(anyhow::anyhow!("not a site effect")));
    };
    let ids = if let Some(source_dungeon) = source_dungeon {
        let policy = selection.escalation.as_ref().ok_or_else(||CallError::Internal(anyhow::anyhow!("no escalation policy")))?;
        policy.by_source.get(&source_dungeon).unwrap_or(&policy.default_candidates)
    } else { &selection.candidates };
    let mut choices=candidates(sde,definitions,source,*family,ids,&selection.candidate_regions)?;
    let allowed=|id:&i64,region:i64|selection.candidate_regions.get(id)
        .or_else(||source_dungeon.and_then(|source|selection.candidate_regions.get(&source)))
        .is_none_or(|regions|regions.contains(&region));
    let mut destinations=destinations(sde,source,*min_jumps,*max_jumps);
    destinations.retain(|system|sde.map.system(*system).and_then(|system|system.region_id)
        .is_some_and(|region|choices.iter().any(|id|allowed(id,region))));
    if choices.is_empty() || destinations.is_empty() { return Err(CallError::Internal(anyhow::anyhow!("compiled site selector has no legal destination/candidate"))); }
    let system=destinations[draw.index(destinations.len())];
    let region=system_info(sde,system)?.region;
    choices.retain(|id|allowed(id,region));
    Ok((system,choices[draw.index(choices.len())]))
}

pub(super) async fn prepare(ex: &(impl Executor + ?Sized), sde: &Sde, definitions: &crate::lua::content::sov_upgrades::Definitions, source: i64, clock: &Clock, effect: &UpgradeEffect, source_dungeon: Option<i64>) -> Result<Site, CallError> {
    let UpgradeEffect::Site { family, selection, .. } = effect else {
        return Err(CallError::Internal(anyhow::anyhow!("not a site effect")));
    };
    let escalation = source_dungeon.is_some();
    let escalation_policy = selection.escalation.as_ref();
    let mut draw = Draw::new(clock, if escalation { "escalation-layout" } else { "layout" });
    let (destination,id)=select(sde,definitions,source,effect,source_dungeon,&mut draw)?;
    let system=&destination;
    let dungeon = sde.dungeons.get(id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("compiled dungeon vanished")))?;
    let signature = if escalation { escalation_policy.and_then(|policy|policy.signature_kind) } else { None };
    use crate::lua::content::sov_upgrades::SignatureKind;
    let archetype=dungeon.archetype
        .ok_or_else(||CallError::Internal(anyhow::anyhow!("site candidate lacks archetype")))?;
    let relic=signature==Some(SignatureKind::Relic) || signature.is_none() && archetype==ARCHETYPE_RELIC;
    let data=signature==Some(SignatureKind::Data) || signature.is_none() && archetype==ARCHETYPE_DATA;
    let kind=if signature==Some(SignatureKind::Mining) {Kind::Anomaly}
        else if *family==SiteFamily::Exploration || escalation {Kind::Signature} else {Kind::Anomaly};
    let strength=if relic {STRENGTH_MAGNETOMETRIC} else if data {STRENGTH_RADAR}
        else if *family==SiteFamily::Mining || signature==Some(SignatureKind::Mining) {STRENGTH_GRAVIMETRIC} else {STRENGTH_ALL};
    let mut taken = system_sites(*system).iter().map(|site| site.target.clone()).collect();
    let ease = selection.scan_ease_by_difficulty.get(&dungeon.difficulty.unwrap_or(1)).copied().unwrap_or(selection.scan_ease);
    let site_id=infinity_storage::dao::exploration::next_site_id(ex).await.map_err(db_err)?;
    let mut site = new_site(site_id,*system, [0.0; 3], kind, strength, ease, &mut taken);
    site.dungeon_id = Some(id);
    site.archetype = Some(archetype);
    site.name_id = dungeon.name_id;
    site.faction = dungeon.faction_id;
    site.difficulty = dungeon.difficulty.unwrap_or(1);
    dungeons::bind_new(&mut site)?;
    let persisted = infinity_storage::dao::exploration::sites(ex, *system).await.map_err(db_err)?;
    let occupied: Vec<_> = persisted.into_iter().map(site_from_row).collect();
    site.pos = position(sde, *system, selection, extent(&site)?, &occupied, &mut draw)?;
    // Signature identity/deviation is generated once and persisted with the site.
    let angle = draw.unit() * std::f64::consts::TAU;
    site.overlay_pos = [site.pos[0] + angle.cos() * site.deviation, site.pos[1] + angle.sin() * site.deviation, site.pos[2]];
    Ok(site)
}
