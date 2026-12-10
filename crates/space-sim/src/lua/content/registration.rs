//! Registration of authored packages into the shared generation.
//! Validates the exact script identities, operation claims and retained bytes;
//! no gameplay or runtime database work is performed here.
use super::*;
pub(in crate::lua) fn register(lua: &Lua, register: &Table, definitions: Arc<Mutex<ContentDefinitions>>, open: Arc<AtomicBool>, root: &Path, script: &str, registration: Vec<u8>, config: &LuaConfig, bundle: Option<Arc<bundle::Bundle>>, sde: Arc<infinity_sde::Sde>, canonical: Arc<CanonicalPackages>) -> mlua::Result<()> {
    let root = root.to_owned();
    let script = script.to_owned();
    let config = config.clone();
    register.set("content", lua.create_function(move |lua, spec: Table| {
        if !open.load(Ordering::Acquire) { return Err(mlua::Error::runtime("registration is closed")); }
        for pair in spec.clone().pairs::<String, Value>() {
            let (key, _) = pair?;
            if !["key", "schema_version", "content_version", "datasets", "state_schema", "operations", "progress_rules"].contains(&key.as_str()) {
                return Err(mlua::Error::runtime("unknown content registration field"));
            }
        }
        let namespace = string(&spec, "key")?;
        let version = string(&spec, "content_version")?;
        let sovereignty = script == "sovereignty_content" && namespace == "sovereignty" && string(&spec, "state_schema")? == "sovereignty_policy_v1";
        let fields = script == "fields_deployables" && namespace == fields_deployables::NAMESPACE && string(&spec, "state_schema")? == "fields_deployables_v1";
        let killmarks = script == "auto_killmarks" && namespace == killmarks::NAMESPACE && string(&spec, "state_schema")? == "auto_killmarks_v1";
        let panic = script == "industrial_invulnerability" && namespace == industrial_invulnerability::NAMESPACE && string(&spec, "state_schema")? == "industrial_invulnerability_v1";
        let adaption = script == "ship_adaption_mgr" && namespace == "ship_adaption" && string(&spec, "state_schema")? == "ship_adaption_chip_v1";
        let daily = script == "daily_goals" && namespace == "daily_goals" && string(&spec, "state_schema")? == "daily_goals_v1";
        let projects = script == "corporation_projects" && namespace == corporation_projects::NAMESPACE && string(&spec, "state_schema")? == "corporation_projects_v1";
        let freelance = script == "freelance_projects" && namespace == freelance_projects::NAMESPACE && string(&spec, "state_schema")? == "freelance_projects_v1";
        let indices = script == "sovereignty_indices" && namespace == indices::NAMESPACE && string(&spec, "state_schema")? == "sovereignty_indices_v1";
        let bays = script == "ship_clone_bays" && namespace == clone_bays::NAMESPACE && string(&spec, "state_schema")? == "ship_clone_bays_v1";
        let loss = script == "ship_loss" && namespace == ship_loss::NAMESPACE && string(&spec, "state_schema")? == "ship_loss_v1";
        let fighters = script == "fighter_mgr" && namespace == fighters::NAMESPACE && string(&spec, "state_schema")? == "fighters_v1";
        let organizations = script == "alliance_governance" && namespace == alliance_governance::NAMESPACE && string(&spec, "state_schema")? == "alliance_governance_v1";
        let standings = script == "alliance_governance" && namespace == corporation_standings::NAMESPACE && string(&spec, "state_schema")? == "corporation_standings_v1";
        let dungeons = script == "exploration_dungeons" && namespace == exploration_dungeons::NAMESPACE && string(&spec, "state_schema")? == "exploration_dungeons_v1";
        let skyhooks = script == "skyhooks" && namespace == skyhooks::NAMESPACE && string(&spec, "state_schema")? == "skyhooks_v1";
        let resources = script == "sov_resources" && namespace == sov_infrastructure::NAMESPACE && string(&spec, "state_schema")? == "sov_infrastructure_v1";
        let workforce = script == "workforce" && namespace == workforce::NAMESPACE && string(&spec, "state_schema")? == "workforce_v1";
        let upgrades = script == "sov_upgrades" && namespace == sov_upgrades::NAMESPACE && string(&spec, "state_schema")? == "sov_upgrades_v1";
        let dens = script == "mercenary_dens" && namespace == mercenary_dens::NAMESPACE && string(&spec, "state_schema")? == "mercenary_dens_v1";
        let activities = script == "mercenary_activities" && namespace == mercenary_activities::NAMESPACE && string(&spec, "state_schema")? == "mercenary_activities_v1";
        let abyss = script == "abyssal" && namespace == abyssal::NAMESPACE && string(&spec, "state_schema")? == "abyssal_v1";
        if !(abyss || sovereignty || adaption || daily || projects || freelance || indices || fields || killmarks || bays || panic || loss || fighters || organizations || standings || dungeons || resources || skyhooks || workforce || upgrades || dens || activities) || !matches!(spec.get::<Value>("schema_version")?, Value::Integer(1)) || version.is_empty() {
            return Err(mlua::Error::runtime("unsupported content identity or schema"));
        }
        if !empty(spec.get("progress_rules")?)? { return Err(mlua::Error::runtime("content progress rules must be empty")); }
        let datasets: Table = spec.get("datasets")?;
        if abyss || sovereignty || daily || projects || freelance || fields || killmarks || bays || panic || loss || organizations || standings || dungeons || resources || skyhooks || workforce || upgrades || dens || activities {
            if !empty(datasets)? { return Err(mlua::Error::runtime("authored content datasets must be empty")); }
        } else if indices || fighters {
            let mut names = Vec::new();
            for pair in datasets.pairs::<Value, Value>() {
                let (index, value) = pair?;
                let (Value::Integer(index), Value::String(value)) = (index, value) else { return Err(mlua::Error::runtime("invalid dataset list")); };
                if index != 1 { return Err(mlua::Error::runtime("invalid dataset list")); }
                names.push(value.to_str()?.to_string());
            }
            let expected = if indices { bundle::INDICES_FAMILY } else { bundle::FIGHTER_FAMILY };
            if names != [expected] { return Err(mlua::Error::runtime("invalid dataset list")); }
        } else {
            let mut names = std::collections::BTreeSet::new();
            let mut count = 0;
            for pair in datasets.pairs::<Value, Value>() {
                let (index, value) = pair?;
                let Value::Integer(index) = index else { return Err(mlua::Error::runtime("invalid dataset list")); };
                let Value::String(value) = value else { return Err(mlua::Error::runtime("invalid dataset name")); };
                if index < 1 || index > bundle::FAMILIES.len() as i64 || !names.insert(value.to_str()?.to_owned()) { return Err(mlua::Error::runtime("invalid dataset list")); }
                count += 1;
            }
            if count != bundle::FAMILIES.len() || !bundle::FAMILIES.iter().all(|name| names.contains(*name)) { return Err(mlua::Error::runtime("missing content dataset")); }
        }
        let operations: Table = spec.get("operations")?;
        let expected: &[&str] = if abyss { &["Compile"] } else if sovereignty { &["InitializeCapital", "CapitalLost", "SelfDestruct", "Council", "Window", "Campaign", "Recon"] } else if daily { &["Assign", "Match", "Cascade", "Project"] } else if projects || freelance { &["Create", "Match"] } else if indices || fields || killmarks || bays || panic || loss || fighters || organizations || standings || dungeons || resources || skyhooks || workforce || upgrades || dens || activities { &["Compile"] } else { &["InjectChips", "ChipExchange"] };
        let mut count = 0;
        for pair in operations.pairs::<Value, Value>() {
            let (index, name) = pair?;
            let Value::Integer(index) = index else { return Err(mlua::Error::runtime("invalid operation list")); };
            let Value::String(name) = name else { return Err(mlua::Error::runtime("invalid operation name")); };
            let slot = usize::try_from(index).ok().and_then(|i| i.checked_sub(1)).and_then(|i| expected.get(i));
            let name = name.to_str()?.to_owned();
            if !matches!(slot, Some(value) if *value == name.as_str()) { return Err(mlua::Error::runtime("unsupported content operations")); }
            count += 1;
        }
        if count != expected.len() { return Err(mlua::Error::runtime("missing content operation")); }
        let package: Arc<Package> = if abyss {
            let source = bytes(&root, "content/abyssal/policy.lua", config.data_file_limit_bytes)?;
            let data = bytes(&root, "content/abyssal/data/definitions.json", config.data_file_limit_bytes)?;
            let compiled = abyssal::compile::compile(lua, &source, &data, &version, &config, Some(&sde))?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, abyssal::compile::retained_data(&compiled)?)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if resources {
            let source = bytes(&root, "content/sov_infrastructure/policy.lua", config.data_file_limit_bytes)?;
            let dataset = serde_json::to_vec(&sde.sov_resources).map_err(mlua::Error::external)?;
            let compiled = sov_infrastructure::compile(lua, &source, &dataset, &config)?;
            let version = compiled.package_version();
            let data = sov_infrastructure::retained_data(&dataset, &compiled)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            verify_row(&row, config.data_file_limit_bytes).map_err(mlua::Error::external)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, Package { row, config: config.clone(), domain: PackageDomain::SovInfrastructure(Arc::new(compiled)) })),
            }
        } else if dungeons {
            let source = bytes(&root, "content/exploration_dungeons/policy.lua", config.data_file_limit_bytes)?;
            let maximum = config.data_file_limit_bytes.checked_mul(RETAINED_SIZE_FACTOR).ok_or_else(|| mlua::Error::runtime("invalid content limit"))?;
            let authored = bytes(&root, "content/exploration_dungeons/data/policy.json", maximum)?;
            let mut compiled = exploration_dungeons::compile(lua, &source, &authored, &version, &config, Some(&sde))?;
            let version = compiled.package_version();
            compiled.version = version.clone();
            let compiled = Arc::new(compiled);
            let data = exploration_dungeons::retained_data(&compiled)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, Package { row, config: config.clone(), domain: PackageDomain::ExplorationDungeons(compiled) })),
            }
        } else if sovereignty {
            let source = bytes(&root, "content/sovereignty/policy.lua", config.data_file_limit_bytes)?;
            let data = bytes(&root, "content/sovereignty/data/policy.json", config.data_file_limit_bytes)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            let package = match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            };
            if !matches!(&package.domain, PackageDomain::Sovereignty(values) if values.transition_ticks.is_some() && values.campaign.is_some() && values.has_recon()) {
                return Err(mlua::Error::runtime("current sovereignty package requires council, campaign and reconnaissance policy"));
            }
            package
        } else if upgrades {
            let source = bytes(&root, "content/sov_upgrades/policy.lua", config.data_file_limit_bytes)?;
            let authored = bytes(&root, "content/sov_upgrades/data/policy.json", config.data_file_limit_bytes)?;
            let compiled = sov_upgrades::compile(lua, &source, &authored, &version, &config, &sde)?;
            let data = sov_upgrades::retained_data(authored, compiled)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if dens {
            let source = bytes(&root, "content/mercenary_dens/policy.lua", config.data_file_limit_bytes)?;
            let authored = bytes(&root, "content/mercenary_dens/data/policy.json", config.data_file_limit_bytes)?;
            let compiled = mercenary_dens::compile(lua, &source, &authored, &version, &config, &sde)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, mercenary_dens::retained_data(authored, compiled)?)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if activities {
            let source = bytes(&root, "content/mercenary_activities/policy.lua", config.data_file_limit_bytes)?;
            let authored = bytes(&root, "content/mercenary_activities/data/policy.json", config.data_file_limit_bytes)?;
            let compiled = mercenary_activities::compile(lua, &source, &authored, &version, &config, &sde)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, mercenary_activities::retained_data(authored, compiled)?)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if organizations || standings || skyhooks || workforce {
            let directory = if workforce { "workforce" } else if skyhooks { "skyhooks" } else if standings { "corporation_standings" } else { "alliance_governance" };
            let source = bytes(&root, &format!("content/{directory}/policy.lua"), config.data_file_limit_bytes)?;
            let data = bytes(&root, &format!("content/{directory}/data/policy.json"), config.data_file_limit_bytes)?;
            let data = if workforce { workforce::retained_data(lua, &source, data, &version, &config)? } else if skyhooks { skyhooks::retained_data(lua, &source, data, &version, &config)? } else { data };
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if freelance {
            // Both project protocols execute the one pure Create/Match interpreter.
            let source = bytes(&root, "content/corporation_projects/policy.lua", config.data_file_limit_bytes)?;
            let authored = bytes(&root, "content/freelance_projects/data/policy.json", config.data_file_limit_bytes)?;
            let compiled = freelance_projects::compile(lua, &source, &authored, &version, &config, &sde)?;
            let data = serde_json::to_vec(&compiled).map_err(mlua::Error::external)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if projects {
            let source = bytes(&root, "content/corporation_projects/policy.lua", config.data_file_limit_bytes)?;
            let data = bytes(&root, "content/corporation_projects/policy.json", config.data_file_limit_bytes)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if daily {
            let source = bytes(&root, "content/daily_goals/policy.lua", config.data_file_limit_bytes)?;
            let data = bytes(&root, "content/daily_goals/data/daily_goals.json", config.data_file_limit_bytes)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if fields {
            let source = bytes(&root, "content/fields_deployables/policy.lua", config.data_file_limit_bytes)?;
            let data = bytes(&root, "content/fields_deployables/data/policy.json", config.data_file_limit_bytes)?;
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if killmarks || bays || panic || loss {
            let (source, data) = if killmarks {
                let source = bytes(&root, "content/auto_killmarks/policy.lua", config.data_file_limit_bytes)?;
                let data = bytes(&root, "content/auto_killmarks/data/policy.json", config.data_file_limit_bytes)?;
                (source, data)
            } else if loss {
                let source = bytes(&root, "content/ship_loss/policy.lua", config.data_file_limit_bytes)?;
                let data = bytes(&root, "content/ship_loss/data/policy.json", config.data_file_limit_bytes)?;
                (source, data)
            } else if bays {
                let source = bytes(&root, "content/ship_clone_bays/policy.lua", config.data_file_limit_bytes)?;
                let authored = bytes(&root, "content/ship_clone_bays/data/policy.json", config.data_file_limit_bytes)?;
                let messages_source = bytes(&root, "content/ship_clone_bays/messages.lua", config.data_file_limit_bytes)?;
                let texts = messages(lua, &messages_source, &config)?;
                let data = clone_bays::retained_data(&authored, &messages_source, &texts)?;
                (source, data)
            } else {
                let bundle = bundle.as_ref().ok_or_else(|| mlua::Error::runtime("industrial invulnerability bundle is not configured"))?;
                if !bundle.has_family(bundle::INDUSTRIAL_INVULNERABILITY_FAMILY) { return Err(mlua::Error::runtime("industrial invulnerability dataset is not published")); }
                let dataset = bundle.files.get(bundle::INDUSTRIAL_INVULNERABILITY_FAMILY).cloned().ok_or_else(|| mlua::Error::runtime("industrial invulnerability dataset is not published"))?;
                let source = bytes(&root, "content/industrial_invulnerability/policy.lua", config.data_file_limit_bytes)?;
                let compiled = industrial_invulnerability::compile(lua, &source, &dataset, &config, Some(sde.as_ref()))?;
                let identity = sde.dbuffs.binding_identity().ok_or_else(|| mlua::Error::runtime("industrial invulnerability binding missing"))?;
                let data = industrial_invulnerability::retained_data(&dataset, sde.dbuffs.authored_binding_bytes(), identity, &compiled)?;
                let maximum = config.data_file_limit_bytes.checked_mul(RETAINED_SIZE_FACTOR).ok_or_else(|| mlua::Error::runtime("invalid content limit"))?;
                if data.len() > maximum { return Err(mlua::Error::runtime("industrial-invulnerability package exceeds size limit")); }
                (source, data)
            };
            let row = package_row(namespace.clone(), version, registration.clone(), source, data)?;
            match reuse(&canonical, &row, &sde)? {
                Some(package) => package,
                None => Arc::new(share_row(&canonical, build_package(lua, row, &config, &sde, daily_goals::model::ValidationContext::Activation(&sde), None)?)),
            }
        } else if indices {
            let bundle = bundle.as_ref().ok_or_else(|| mlua::Error::runtime("indices bundle is not configured"))?;
            if !bundle.has_family(bundle::INDICES_FAMILY) { return Err(mlua::Error::runtime("indices dataset is not published")); }
            let dataset = bundle.files.get(bundle::INDICES_FAMILY).cloned().ok_or_else(|| mlua::Error::runtime("indices dataset is not published"))?;
            let source = bytes(&root, "content/sovereignty_indices/policy.lua", config.data_file_limit_bytes)?;
            let authored = bytes(&root, "content/sovereignty_indices/data/policy.json", config.data_file_limit_bytes)?;
            if indices::authored_version(&authored)? != version { return Err(mlua::Error::runtime("indices policy version mismatch")); }
            let version = format!("{version}/{}", sha256_hex(&dataset));
            let key = (namespace.clone(), version.clone());
            let build = |compiled: Arc<indices::Definitions>| -> mlua::Result<Package> {
                let data = indices::retained_data(&authored, &dataset, &compiled)?;
                let maximum = config.data_file_limit_bytes.checked_mul(RETAINED_SIZE_FACTOR).ok_or_else(|| mlua::Error::runtime("invalid content limit"))?;
                if data.len() > maximum || registration.len() > config.data_file_limit_bytes { return Err(mlua::Error::runtime("indices package exceeds size limit")); }
                Ok(Package { row: package_row(namespace.clone(), version.clone(), registration.clone(), source.clone(), data)?, config: config.clone(), domain: PackageDomain::SovereigntyIndices(compiled) })
            };
            let compile = || indices::compile(lua, &source, &authored, &dataset, &config, Some(sde.as_ref())).map(Arc::new);
            match canonical.get(&key).and_then(|hit| hit.package.as_ref().and_then(|package| match &package.domain { PackageDomain::SovereigntyIndices(definitions) => Some(definitions.clone()), _ => None })) {
                Some(compiled) => match reuse(&canonical, &build(compiled)?.row, &sde)? {
                    Some(package) => package,
                    None => Arc::new(build(compile()?)?),
                },
                None => Arc::new(build(compile()?)?),
            }
        } else if fighters {
            let bundle = bundle.as_ref().ok_or_else(|| mlua::Error::runtime("fighter bundle is not configured"))?;
            if !bundle.has_family(bundle::FIGHTER_FAMILY) { return Err(mlua::Error::runtime("fighter dataset is not published")); }
            let envelope = bundle.files.get(bundle::FIGHTER_FAMILY).cloned().ok_or_else(|| mlua::Error::runtime("fighter dataset is not published"))?;
            let source = bytes(&root, "content/fighters/rules.lua", config.data_file_limit_bytes)?;
            let authored = bytes(&root, "content/fighters/data/policy.json", config.data_file_limit_bytes)?;
            let messages = bytes(&root, "content/fighters/messages.lua", config.data_file_limit_bytes)?;
            let version = format!("{version}/{}", sha256_hex(&envelope));
            let key = (namespace.clone(), version.clone());
            let build = |compiled: std::sync::Arc<fighters::Definitions>| -> mlua::Result<Package> {
                let data = fighters::retained_data(&authored, &envelope, &messages, &compiled)?;
                let maximum = config.data_file_limit_bytes.checked_mul(RETAINED_SIZE_FACTOR).ok_or_else(|| mlua::Error::runtime("invalid content limit"))?;
                if data.len() > maximum || registration.len() > config.data_file_limit_bytes { return Err(mlua::Error::runtime("fighter package exceeds size limit")); }
                Ok(Package { row: package_row(namespace.clone(), version.clone(), registration.clone(), source.clone(), data)?, config: config.clone(), domain: PackageDomain::Fighters(compiled) })
            };
            let compile = || fighters::compile(lua, &source, &authored, &envelope, &messages, &config, Some(sde.as_ref())).map(std::sync::Arc::new);
            match canonical.get(&key).and_then(|hit| hit.package.as_ref().and_then(|package| match &package.domain { PackageDomain::Fighters(definitions) => Some(definitions.clone()), _ => None })) {
                Some(compiled) => match reuse(&canonical, &build(compiled)?.row, &sde)? {
                    Some(package) => package,
                    None => Arc::new(build(compile()?)?),
                },
                None => Arc::new(build(compile()?)?),
            }
        } else {
            let bundle = bundle.as_ref().ok_or_else(|| mlua::Error::runtime("adaptation bundle is not configured"))?;
            let source = bytes(&root, "content/ship_adaption/policy.lua", config.data_file_limit_bytes)?;
            let messages_source = bytes(&root, "content/ship_adaption/messages.lua", config.data_file_limit_bytes)?;
            protocol::validate().map_err(|e| mlua::Error::runtime(e.to_string()))?;
            if !matches!(run_adaption(lua, &source, &config, None, Value::Nil, None)?, Value::Boolean(true)) { return Err(mlua::Error::runtime("invalid adaptation policy")); }
            let texts = messages(lua, &messages_source, &config)?;
            let version = format!("{version}/{}", bundle.manifest_hash());
            let key = (namespace.clone(), version.clone());
            let build = |catalogue: Arc<adaption::Definitions>| -> mlua::Result<Package> {
                let data = serde_json::to_vec(&AdaptionDataRef { bundle, messages_source: &messages_source, messages: &texts, catalogue: catalogue.as_ref() }).map_err(mlua::Error::external)?;
                let maximum = config.data_file_limit_bytes.checked_mul(RETAINED_SIZE_FACTOR).ok_or_else(|| mlua::Error::runtime("invalid content limit"))?;
                if data.len() > maximum || registration.len() > config.data_file_limit_bytes { return Err(mlua::Error::runtime("adaptation package exceeds size limit")); }
                Ok(Package { row: package_row(namespace.clone(), version.clone(), registration.clone(), source.clone(), data)?, config: config.clone(), domain: PackageDomain::Adaption(catalogue) })
            };
            let rebuild = || adaption::build(bundle, &sde, texts.clone()).map(Arc::new).map_err(|e| mlua::Error::runtime(e.to_string()));
            match canonical.get(&key).and_then(|hit| hit.adaption.clone().or_else(|| hit.package.as_ref().and_then(|package| package.adaption().cloned()))) {
                Some(definitions) => {
                    let candidate = build(definitions)?;
                    match reuse(&canonical, &candidate.row, &sde)? {
                        Some(package) => package,
                        None if canonical.get(&key).is_some_and(|hit| hit.row.as_ref() == candidate.row.as_ref()) => Arc::new(share_row(&canonical, candidate)),
                        None => Arc::new(build(rebuild()?)?),
                    }
                }
                None => Arc::new(build(rebuild()?)?),
            }
        };
        let mut definitions = infinity_core::poison::lock_or_exit(definitions.lock());
        if definitions.packages.contains_key(&namespace) { return Err(mlua::Error::runtime("duplicate content namespace")); }
        definitions.packages.insert(namespace, package);
        Ok(())
    })?)
}
