//! Explicit synthetic SDE test support, constructed through production row/parser APIs.
//! Inventory, dogma and map remain empty. Validators that reject empty catalogues
//! receive isolated minimal legal synthetic inputs, not production defaults.
use crate::{self as model, Sde};
use infinity_core::consts::{REF_MARKET_TRANSACTION, REF_MARKET_ESCROW, REF_BROKER_FEE, REF_TRANSACTION_TAX, REF_MARKET_SECURITY_TAX};

pub fn empty(binding_bytes: &'static [u8], super_weapon_content: &str) -> Sde {
    let types = model::types::Types::from_rows(vec![], vec![], vec![], vec![], vec![], vec![]);
    let dogma = model::dogma::Dogma::from_rows(vec![], vec![], vec![]);
    let crates = model::crates::Crates::from_rows(vec![], "", &types).unwrap();
    let crimewatch = model::crimewatch::Crimewatch::from_rows(vec![], &types).unwrap();
    let dynamic_items = model::dynamic_items::DynamicItems::from_rows(vec![], &types, &dogma);
    let compression = model::compression::Compression::from_rows(vec![model::rows::compression::CompressionRow {
        source: Some("1".into()), output: Some("2".into()),
    }], |id| [1, 2].contains(&id)).unwrap();
    let accounting = model::accounting::Accounting::from_rows(
        [REF_MARKET_TRANSACTION, REF_MARKET_ESCROW, REF_BROKER_FEE, REF_TRANSACTION_TAX, REF_MARKET_SECURITY_TAX]
            .into_iter().map(|id| model::rows::accounting::EntryType { id, name_id: 1 }).collect(),
    ).unwrap();
    let roles = [0, 1].into_iter().map(|bit| model::rows::corporation_roles::RoleRow {
        key: Some(bit.to_string()), embedded_key: Some(bit.to_string()), name: Some(format!("synthetic role {bit}")),
    }).collect();
    let groups = [
        (1, 1, "roles", "grantableRoles", 0),
        (2, 2, "rolesAtHQ", "grantableRolesAtHQ", 1),
        (3, 2, "rolesAtBase", "grantableRolesAtBase", 1),
        (4, 2, "rolesAtOther", "grantableRolesAtOther", 1),
    ].into_iter().map(|(id, mask, applies, grantable, locational)| model::rows::corporation_roles::GroupRow {
        key: Some(id.to_string()), embedded_key: Some(id.to_string()), mask: Some(mask),
        applies: Some(applies.into()), grantable: Some(grantable.into()), locational: Some(locational), divisional: Some(0),
    }).collect();
    let skill_plans = model::skill_plans::SkillPlans::from_rows(vec![], vec![], vec![], |_| false).unwrap();
    let rapid_licences = model::rapid_licences::RapidLicences::from_rows(
        vec![r#"{"_key":1,"typeID":1,"skillLevels":[{"skillID":1,"level":1}]}"#.into()],
        |_| false, |_| false, &skill_plans).unwrap();
    let clone_grades = model::clone_grades::CloneGrades::from_rows(
        model::clone_grades::ALPHA_RACES.into_iter().map(|race|
            format!(r#"{{"_key":{race},"skills":[{{"typeID":1,"level":1}}]}}"#)).collect(),
        |id| id == 1).unwrap();
    Sde {
        agents_in_space: model::agents_in_space::AgentsInSpace::default(),
        achievements: infinity_content::achievements::Achievements::load(
            infinity_content::retail::cdn("achievements").expect("embedded achievement catalogue"),
        ).expect("valid embedded achievement catalogue"),
        legacy_achievements: model::legacy_achievements::Definitions::default(),
        achievement_policy: model::achievement_policy::Definitions::default(),
        character_titles: infinity_content::character_titles::Titles::load(
            infinity_content::retail::cdn("titles").expect("embedded title catalogue"),
        ).expect("valid embedded title catalogue"),
        contribution_methods: model::contribution_methods::ContributionMethods::from_rows(vec![]).unwrap(),
        types, crates, crimewatch, compression, dogma, dynamic_items, accounting,
        space_components: model::space_components::SpaceComponents::default(),
        sovereignty: sovereignty::empty(),
        sov_resources: model::sov_resources::Resources::default(),
        dbuffs: model::dbuff::Dbuffs::from_rows(vec![], binding_bytes).unwrap(),
        expert_systems: model::expert_systems::ExpertSystems::from_rows(vec![], |_| None).unwrap(),
        skill_plans, rapid_licences, clone_grades,
        map: model::map::Map::from_rows(vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]).unwrap(),
        missions: model::missions::Missions::from_rows(vec![], vec![], vec![]),
        graphic_locations: model::graphic_locations::GraphicLocations::from_rows(vec![]).unwrap(),
        dungeons: model::dungeons::Dungeons::from_rows(vec![]),
        factions: model::factions::Factions::from_rows(vec![]),
        corporation_roles: model::corporation_roles::CorporationRoles::from_rows(roles, groups).unwrap(),
        npc_corporations: model::corporations::NpcCorporations::from_rows(vec![]),
        localization: model::localization::Localization::from_rows(vec![], vec![]),
        wrecks: model::wrecks::Wrecks::from_rows(vec![], vec![]).unwrap(),
        industry: model::industry::Industry::from_rows(vec![], vec![], vec![]),
        store: model::store::Store::from_rows(vec![], vec![], vec![], vec![], vec![]),
        ship_skins: model::ship_skins::ShipSkins::from_rows(vec![], vec![]),
        characters: model::characters::Characters::from_rows(vec![], vec![], vec![], vec![], vec![]),
        // Empty catalogue never evaluates the supplied fitting policies.
        rookie_fits: std::sync::Arc::new(model::rookie_fits::RookieFits::parse("[]", |_| None, |_| None, |_, _| 0.0,
            [], |_| false, 1, |_, _, _| false).unwrap()),
        typelists: model::typelists::TypeLists::from_rows(&std::collections::HashSet::new(), vec![]).unwrap(),
        prices: model::prices::Prices::from_rows(vec![]),
        lp_offers: model::lp_offers::LpOffers::from_rows(vec![]).unwrap(),
        repairable_ship: repairable_ship::empty(),
        super_weapons: super_weapons::empty(super_weapon_content),
        soul_bound: model::soul_bound::SoulBound::from_rows(vec![r#"{"defaultUnbindItem":{"typeID":1,"amount":1},"unbindSoulBoundItems":{}}"#.into()], |id| id == 1).unwrap(),
    }
}

pub mod sovereignty;
pub mod repairable_ship;
pub mod super_weapons;
pub mod types;
pub mod dogma;
