use super::*;
use serde_json::json;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("adaption-test-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

fn fixture() -> (Temp, PathBuf, PathBuf, PathBuf) {
    let temp = Temp::new();
    let source = temp.0.join("input"); let output = temp.0.join("output"); let constants = temp.0.join("const.py");
    fs::create_dir(&source).unwrap(); fs::create_dir(source.join("datasets")).unwrap(); fs::create_dir(&output).unwrap();
    fs::write(&constants, "First = 19\nSecond = 23\nTypeAdaptionChips = (\n    Second,\n    First,\n)\n").unwrap();
    let mut datasets = serde_json::Map::new();
    for family in input::FAMILIES {
        let path = format!("datasets/{family}.json");
        let singleton = family == "shipadaptionconfig" || family == "shipadaptionchipexchangeconfig";
        let enum_family = family == "shipadaptionnodetypes" || family == "shipadaptionnodeunlocktypes";
        let record = if singleton { json!({"key":"","data":{}}) } else if enum_family { json!({"key":"0","data":{"_key":0}}) } else { json!({"key":"17","data":{"_key":17}}) };
        let data = serde_json::to_vec(&json!({"client_build":"synthetic", "schema":"cfsd-adaptation-dataset", "schema_version":1, "source_resource":"synthetic", "records":[record]})).unwrap();
        fs::write(source.join(&path), &data).unwrap();
        datasets.insert(family.into(), json!({"path":path,"records":1,"sha256":input::hash(&data)}));
    }
    fs::write(source.join("manifest.json"), serde_json::to_vec(&json!({"schema":"cfsd-adaptation-bundle", "schema_version":1, "client_build":"synthetic", "datasets":datasets, "validation":{"incomplete_for_gameplay":true}})).unwrap()).unwrap();
    (temp, source, constants, output)
}

#[test]
fn dataset_discriminator_is_rejected_at_bundle_root() {
    let (_temp, source, _, _) = fixture();
    let path = source.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["schema"] = json!("cfsd-adaptation-dataset");
    fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(input::load(&source).err().unwrap().to_string(), "unsupported source manifest schema");
}

#[test]
fn constants_are_restricted_and_sorted() {
    let (ids, names) = input::constants(b"Alpha = 23\nBeta = 19\nTypeAdaptionChips = (Alpha, Beta,)\n").unwrap();
    assert_eq!(ids, vec![19, 23]); assert_eq!(names, vec!["Alpha", "Beta"]);
    for source in ["Alpha = 1 + 2\nTypeAdaptionChips = (Alpha,)\n", "Alpha = 0\nTypeAdaptionChips = (Alpha,)\n", "Alpha = 2\nAlpha = 3\nTypeAdaptionChips = (Alpha,)\n", "Alpha = 2\nTypeAdaptionChips = (Alpha, Alpha)\n"] {
        assert!(input::constants(source.as_bytes()).is_err());
    }
}

#[test]
fn constants_ignore_indented_suite_assignments() {
    assert!(input::constants(b"if True:\n    Alpha = 2\nTypeAdaptionChips = (Alpha,)\n").is_err());
    assert!(input::constants(b"Alpha = 2\nif True:\n    TypeAdaptionChips = (Alpha,)\n").is_err());
    assert_eq!(input::constants(b"Alpha = 2\nTypeAdaptionChips = (\n    Alpha,\n)\n").unwrap().0, vec![2]);
}

#[test]
fn contained_dataset_alias_is_rejected() {
    let (_temp, source, _, _) = fixture();
    let manifest_path = source.join("manifest.json");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let family = input::FAMILIES[0];
    fs::copy(source.join(format!("datasets/{family}.json")), source.join("datasets/alias.json")).unwrap();
    manifest["datasets"][family]["path"] = json!("datasets/alias.json");
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(input::load(&source).is_err());
}

#[test]
fn publication_is_stable_and_failure_preserves_current() {
    let (_temp, source, constants, output) = fixture();
    let adaption = || Some((source.as_path(), constants.as_path()));
    let first = publish(adaption(), None, None, None, &output, true).unwrap();
    assert_eq!(first, publish(adaption(), None, None, None, &output, true).unwrap());
    let current = fs::read(output.join("current")).unwrap();
    let manifest: Value = serde_json::from_slice(&fs::read(output.join(&first).join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 2);
    assert_eq!(manifest["adaption"]["chip_types"], json!([19, 23]));
    assert_eq!(manifest["adaption"]["validation"]["scope"], "chip-ledger");
    assert_eq!(manifest["adaption"]["provenance"]["source_validation"]["incomplete_for_gameplay"], true);
    fs::write(&constants, "TypeAdaptionChips = (Unknown,)\n").unwrap();
    assert!(publish(adaption(), None, None, None, &output, true).is_err());
    assert_eq!(fs::read(output.join("current")).unwrap(), current);
}

#[test]
fn malformed_and_changed_bundle_is_rejected() {
    let (_temp, source, constants, output) = fixture();
    let adaption = Some((source.as_path(), constants.as_path()));
    let path = source.join("manifest.json");
    let original = fs::read(&path).unwrap();
    let mut manifest: Value = serde_json::from_slice(&original).unwrap();
    manifest["datasets"].as_object_mut().unwrap().remove(input::FAMILIES[0]);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(publish(adaption, None, None, None, &output, false).is_err());
    manifest = serde_json::from_slice(&original).unwrap();
    manifest["datasets"][input::FAMILIES[0]]["path"] = json!("../escape");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(publish(adaption, None, None, None, &output, false).is_err());
    fs::write(&path, original).unwrap();
    fs::write(source.join(format!("datasets/{}.json", input::FAMILIES[0])), b"{}").unwrap();
    assert!(publish(adaption, None, None, None, &output, false).is_err());
}

#[test]
fn count_build_and_null_are_checked_before_publication() {
    let (_temp, source, constants, output) = fixture();
    let adaption = Some((source.as_path(), constants.as_path()));
    let path = source.join("manifest.json");
    let original = fs::read(&path).unwrap();
    let mut manifest: Value = serde_json::from_slice(&original).unwrap();
    manifest["datasets"][input::FAMILIES[0]]["records"] = json!(2);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(publish(adaption, None, None, None, &output, false).is_err());
    manifest = serde_json::from_slice(&original).unwrap();
    manifest["client_build"] = json!("other-build");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(publish(adaption, None, None, None, &output, false).is_err());
    manifest = serde_json::from_slice(&original).unwrap();
    manifest["validation"]["invalid"] = Value::Null;
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(publish(adaption, None, None, None, &output, false).is_err());
}

#[test]
fn mixed_domains_require_equal_build_and_a_domain() {
    let (_temp, source, constants, output) = fixture();
    assert!(publish(None, None, None, None, &output, false).is_err());
    assert!(publish(Some((source.as_path(), constants.as_path())), Some((source.as_path(), "other-build")), None, None, &output, false).is_err());
    assert!(!output.join("current").exists());
}

#[test]
fn damaged_existing_package_does_not_switch_current() {
    let (_temp, source, constants, output) = fixture();
    let adaption = Some((source.as_path(), constants.as_path()));
    let package = publish(adaption, None, None, None, &output, true).unwrap();
    let before = fs::read(output.join("current")).unwrap();
    fs::write(output.join(package).join("manifest.json"), b"damaged").unwrap();
    assert!(publish(adaption, None, None, None, &output, true).is_err());
    assert_eq!(fs::read(output.join("current")).unwrap(), before);
}

#[test]
fn schema_singleton_and_key_identity_are_checked() {
    for (family, mutation) in [
        ("shipadaptionnodes", 0),
        ("shipadaptionnodes", 1),
        ("shipadaptionconfig", 2),
    ] {
        let (_temp, source, constants, output) = fixture();
        let path = source.join(format!("datasets/{family}.json"));
        let mut dataset: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match mutation {
            0 => dataset["schema"] = json!("unknown"),
            1 => dataset["records"][0]["data"]["_key"] = json!(29),
            _ => dataset["records"][0]["key"] = json!("1"),
        }
        let data = serde_json::to_vec(&dataset).unwrap();
        fs::write(path, &data).unwrap();
        let manifest_path = source.join("manifest.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["datasets"][family]["sha256"] = json!(input::hash(&data));
        fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(publish(Some((source.as_path(), constants.as_path())), None, None, None, &output, false).is_err());
    }
}

#[test]
fn panic_publication_extracts_literals_and_preserves_pointer_on_invalid_input() {
    let (temp, _, _, output) = fixture();
    let root = temp.0.join("client");
    fs::create_dir_all(root.join("dbuff/common")).unwrap();
    let values = [(3, -50.0), (4, 100.0), (5, 1.0), (6, 1.0), (8, -99.99), (9, -90.0),
        (55, -75.0), (56, 100.0), (57, 1.0), (58, -101.0), (59, 1.0), (61, 1.0)];
    let constants = values.iter().map(|(id, _)| format!("value{id} = {id}\n")).collect::<String>();
    let mapping = format!("DBUFF_VALUES = {{{}}}\n", values.iter().map(|(id, value)|
        format!("(dbuff.const.value{id}): {value}")).collect::<Vec<_>>().join(", "));
    fs::write(root.join("dbuff/const.py"), &constants).unwrap();
    fs::write(root.join("dbuff/common/industrialInvulnConst.py"), &mapping).unwrap();
    let args = || vec!["--panic-source".to_owned(), root.to_str().unwrap().to_owned(),
        "--client-build".to_owned(), "synthetic".to_owned(), "--output".to_owned(),
        output.to_str().unwrap().to_owned(), "--publish".to_owned()].into_iter();
    run(args()).unwrap();
    let current = fs::read(output.join("current")).unwrap();
    let path = std::str::from_utf8(&current).unwrap().trim_end();
    let manifest: Value = serde_json::from_slice(&fs::read(output.join(path).join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["client_build"], "synthetic");
    assert_eq!(manifest["sources"].as_object().unwrap().len(), 2);
    for (name, contents) in [("dbuff/const.py", &constants), ("dbuff/common/industrialInvulnConst.py", &mapping)] {
        assert_eq!(manifest["sources"][name]["sha256"], input::hash(contents.as_bytes()));
        assert_eq!(manifest["sources"][name]["bytes"], contents.len());
    }
    let dataset: Value = serde_json::from_slice(&fs::read(output.join(path).join("datasets/industrialinvulnerability.json")).unwrap()).unwrap();
    let actual = dataset["records"][0]["data"]["authored"]["values"].as_object().unwrap();
    assert_eq!(actual.len(), 12);
    for (id, captured) in values {
        assert_eq!(actual[&id.to_string()], json!(if id == 58 { -100.0 } else { captured }));
    }
    assert!(dataset["records"][0]["data"]["authored"]["provenance"].as_str().unwrap().contains("captured -101"));
    fs::write(root.join("dbuff/common/industrialInvulnConst.py"), mapping.replace("-101", "1+2")).unwrap();
    assert!(run(args()).is_err());
    assert_eq!(fs::read(output.join("current")).unwrap(), current);
}

/// Original fighter caches: 36 ability definitions and 97 mapped types.
struct FighterCaches { root: PathBuf, groups: BTreeMap<i32, i32>, abilities: Vec<(String, Value)>, types: Vec<(String, Value)> }

fn fighter_cache(path: &Path, rows: &[(String, Value)]) {
    let connection = rusqlite::Connection::open(path).unwrap();
    connection.execute("CREATE TABLE cache (key TEXT PRIMARY KEY, value TEXT, time FLOAT)", []).unwrap();
    for (key, value) in rows {
        connection.execute("INSERT INTO cache (key, value, time) VALUES (?1, ?2, 0)", (&key, value.to_string())).unwrap();
    }
}

impl FighterCaches {
    fn new(temp: &Temp) -> Self {
        let root = temp.0.join("staticdata");
        fs::create_dir(&root).unwrap();
        let abilities = (1..=36).map(|id| (id.to_string(), json!({"targetMode": "itemTargeted", "displayNameID": 1, "iconID": 2, "disallowInLowSec": false, "disallowInHighSec": true}))).collect();
        let mut groups = BTreeMap::new();
        let types = (0..97).map(|index| {
            let group = [1652, 1537, 1653, 4777, 4778, 4779][index % 6];
            groups.insert(1000 + index as i32, group);
            (format!("{}", 1000 + index), json!({
                "abilitySlot0": { "abilityID": 22 },
                "abilitySlot1": { "abilityID": 9, "cooldownSeconds": 60 },
                "abilitySlot2": { "abilityID": 18, "charges": { "chargeCount": 18, "rearmTimeSeconds": 4.0 } },
            }))
        }).collect();
        Self { root, groups, abilities, types }
    }

    fn write(&self) {
        fighter_cache(&self.root.join("fighterabilities.static"), &self.abilities);
        fighter_cache(&self.root.join("fighterabilitiesbytype.static"), &self.types);
    }

    fn extract(&self) -> Result<fighters::Extracted> {
        fighters::extract(&self.root, "build-a", &self.groups, &fighters::ClassGroups { light: &fighters::LIGHT, support: &fighters::SUPPORT, heavy: &fighters::HEAVY, standup_light: &fighters::STANDUP_LIGHT, standup_support: &fighters::STANDUP_SUPPORT, standup_heavy: &fighters::STANDUP_HEAVY })
    }
}

#[test]
fn fighter_rows_extract_and_publish_numeric_identity() {
    let temp = Temp::new();
    let caches = FighterCaches::new(&temp);
    caches.write();
    let extracted = caches.extract().unwrap();
    let envelope: Value = serde_json::from_slice(&extracted.bytes).unwrap();
    let data = &envelope["records"][0]["data"];
    assert_eq!((extracted.sources.len(), data["classes"].as_object().unwrap().values().map(|count| count.as_u64().unwrap()).sum::<u64>()), (2, 97));
    assert_eq!(data["classes"]["LIGHT"], 17);
    assert_eq!((data["types"][0]["key"].clone(), data["types"][0]["class"].clone()), (json!(1000), json!("LIGHT")));
    assert_eq!(data["types"][0]["data"]["abilitySlot2"]["charges"]["chargeCount"], 18);
    assert_eq!((data["referenced_abilities"].clone(), data["unused_ability_ids"].as_array().unwrap().len()), (json!(3), 33));

    let output = temp.0.join("output");
    fs::create_dir(&output).unwrap();
    let relative = publish(None, None, None, Some((caches.root.as_path(), "build-a", &caches.groups, &fighters::ClassGroups { light: &fighters::LIGHT, support: &fighters::SUPPORT, heavy: &fighters::HEAVY, standup_light: &fighters::STANDUP_LIGHT, standup_support: &fighters::STANDUP_SUPPORT, standup_heavy: &fighters::STANDUP_HEAVY })), &output, true).unwrap();
    let manifest: Value = serde_json::from_slice(&fs::read(output.join(&relative).join("manifest.json")).unwrap()).unwrap();
    assert_eq!((manifest["datasets"][fighters::FAMILY]["records"].clone(), manifest["sources"].as_object().unwrap().len()), (json!(1), 2));
    assert_eq!(fs::read_to_string(output.join("current")).unwrap().trim_end(), relative);
}

#[test]
fn fighter_rows_with_bad_inputs_are_rejected() {
    let temp = Temp::new();
    let mut caches = FighterCaches::new(&temp);
    caches.types[0].1 = json!({"abilitySlot0": {"abilityID": 99}});
    caches.write();
    assert!(caches.extract().is_err());
    assert!(fighters::extract(&caches.root, "a/b", &caches.groups, &fighters::ClassGroups { light: &fighters::LIGHT, support: &fighters::SUPPORT, heavy: &fighters::HEAVY, standup_light: &fighters::STANDUP_LIGHT, standup_support: &fighters::STANDUP_SUPPORT, standup_heavy: &fighters::STANDUP_HEAVY }).is_err());
    assert!(fighters::extract(&caches.root, "build-a", &BTreeMap::new(), &fighters::ClassGroups { light: &fighters::LIGHT, support: &fighters::SUPPORT, heavy: &fighters::HEAVY, standup_light: &fighters::STANDUP_LIGHT, standup_support: &fighters::STANDUP_SUPPORT, standup_heavy: &fighters::STANDUP_HEAVY }).is_err());

    let temp = Temp::new();
    let mut caches = FighterCaches::new(&temp);
    caches.abilities[0].1 = json!({"targetMode": "sideways"});
    caches.types[0].1 = json!({"abilitySlot0": {"abilityID": 22}, "abilitySlot3": {"abilityID": 22}});
    caches.write();
    assert!(caches.extract().is_err());
}
