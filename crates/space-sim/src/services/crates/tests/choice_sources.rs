//! External native catalogue expectations and minimal authored regression policy.
//! The complete client-derived directory stays outside the repository and is
//! loaded before RPCs; only provenance hashes and mandatory business cases live here.
use std::sync::LazyLock;

type Catalogue = Vec<(i32, Vec<(i32, i64, bool)>)>;
/// Frozen source identities; no catalogue bytes are embedded in the test binary.
const CATALOGUE_SHA256: &str = "16b0e1a7dffdefe765709381dfc7f657d0effdbebd0caefd3bac0a656331c3af";
const NATIVE_SHA256: &str = "21aa6201892726269c41202994e98c01afc9042344634883306bfdc6972510eb";
/// SHA256 of the native choice tuples, sorted by source and then reward tuple.
const SEMANTIC_SHA256: &str = "445106defe7ff5cedca061a8cdd966678c290e239059f408744bc11fb74b1556";
/// Minimal authored business regressions: choose one option, never grant all.
const MANDATORY: &[(i32, &[(i32, i64, bool)])] = &[
    (72409, &[(64093,125,false),(64094,50,false),(64095,20,false)]),
    (72410, &[(64093,500,false),(64094,200,false),(64095,80,false)]),
    (78996, &[(47904,1,true),(47892,1,true),(47896,1,true),(47888,1,true),(47900,1,true)]),
    (91498, &[(91503,1,true),(91502,1,true),(91501,1,true)]),
];
pub(super) static CHOICES: LazyLock<Catalogue> = LazyLock::new(|| {
    let path=std::env::var_os("CRATE_CHOICE_CATALOGUE_SOURCE").expect("provide the independent external crate JSONL source");
    let bytes=std::fs::read(path).expect("read independent crate JSONL");
    let source_hash=infinity_core::hash::sha256_hex(&bytes);
    assert_eq!(source_hash,CATALOGUE_SHA256,"independent catalogue source receipt changed");
    let native_path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../db/sde_native/crates.sql.gz");
    let native_hash=infinity_core::hash::sha256_hex(&std::fs::read(native_path).expect("read current native crate source digest"));
    assert_eq!(native_hash,NATIVE_SHA256,"current native dump differs from the independently frozen source");
    let mut catalogue=Catalogue::new();
    for line in std::str::from_utf8(&bytes).expect("UTF8 catalogue JSONL").lines() {
        let row:serde_json::Value=serde_json::from_str(line).expect("crate JSONL row");
        let Some(options)=row["fixedCustomLootItems"].as_array().filter(|options| !options.is_empty()) else { continue };
        let type_id=i32::try_from(row["type_id"].as_i64().expect("source type_id")).unwrap();
        let choices=options.iter().map(|option| {
            let reward=i32::try_from(option["loottypeid"].as_i64().expect("reward type")).unwrap();
            let quantity=option["lootcount"].as_i64().expect("reward count");
            let binding=option["lootsoulbound"].as_i64().expect("native binding flag");
            assert!(reward>0 && quantity>0 && matches!(binding,0|1));
            (reward,quantity,binding==1)
        }).collect::<Vec<_>>();
        catalogue.push((type_id,choices));
    }
    catalogue.sort_unstable_by_key(|(id,_)| *id);
    assert_eq!(catalogue.len(),71);
    assert_eq!(catalogue.iter().map(|(_,options)| options.len()).sum::<usize>(),499);
    assert!(catalogue.windows(2).all(|pair| pair[0].0<pair[1].0),"unique complete source definitions");
    let mut canonical=catalogue.clone();
    for (_,options) in &mut canonical { options.sort_unstable(); }
    assert_eq!(infinity_core::hash::sha256_hex(&serde_json::to_vec(&canonical).unwrap()),SEMANTIC_SHA256,"external choices must match frozen native source semantics");
    for &(id,expected) in MANDATORY {
        let actual=&canonical.iter().find(|(source,_)| *source==id).unwrap().1;
        let mut expected=expected.to_vec(); expected.sort_unstable();
        assert_eq!(*actual,expected,"mandatory choice business contract");
    }
    if std::env::var_os("CRATE_CHOICE_CAPTURE_DIR").is_some() {
        let receipt:serde_json::Value=serde_json::from_str(&std::env::var("CRATE_CHOICE_CAPTURE_RECEIPT").expect("actual source/binary/run receipt")).unwrap();
        assert_eq!(receipt["source"]["catalogue_sha256"].as_str(),Some(source_hash.as_str()));
        assert_eq!(receipt["source"]["native_crates_sha256"].as_str(),Some(native_hash.as_str()));
    }
    eprintln!("crate choice independent source loaded BEFORE RPC filetime={} catalogue_sha256={source_hash} native_crates_sha256={native_hash} definitions=71 options=499 semantic_sha256={SEMANTIC_SHA256}",infinity_core::time::filetime_now());
    catalogue
});
/// Content-research inventory: 66 published and 36 unpublished unresolved crates.
pub(super) const UNRESOLVED: &[i32] = &[
    43682, 43683, 43684, 43685, 43686, 43687, 43688, 43689, 43690, 43691, 43692, 43693,
    43695, 43696, 43697, 43698, 48374, 48375, 48376, 48377, 48378, 48379, 48534, 48535,
    48536, 48761, 55358, 55359, 57279, 57280, 57281, 59755, 60096, 60253, 60611, 60821,
    61813, 64415, 73832, 75661, 76899, 76986, 78867, 78872, 78873, 78874, 79117, 79118,
    80382, 80625, 80626, 80837, 80838, 80839, 84611, 85787, 85880, 87207, 87208, 87360,
    88852, 88853, 93640, 93641, 93642, 93643, 44187, 44188, 44189, 44190, 44191, 44192,
    44194, 44195, 44197, 44198, 44199, 46460, 46461, 46462, 46463, 46464, 46465, 46469,
    46470, 46471, 46472, 46473, 46474, 46478, 46479, 46480, 46481, 46482, 46483, 48762,
    54257, 54356, 54357, 54358, 54647, 62343,
];
