//! Deployment file authentication without a database or current SDE.
use super::*;

#[test]
fn immutable_files_authenticate_before_recovery() {
    let root = std::env::temp_dir().join(format!("lua-pack-{}", crate::handshake::random_u64()));
    let config = LuaConfig { content_pack_dir: root.to_string_lossy().into_owned(), ..Default::default() };
    let package = super::super::package_row("sovereignty".into(), "1".into(), b"registration".to_vec(),
        b"source".to_vec(), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sovereignty/data/policy.json")).to_vec()).unwrap();
    let result = std::panic::catch_unwind(|| {
        persist(&config, &package).unwrap();
        persist(&config, &package).unwrap();
        assert!(load(&config, &package.identity).unwrap() == *package);
        let file = path(&config, &package.identity);
        let original = fs::read(&file).unwrap();
        let mut wrong = (*package).clone();
        wrong.identity.version.push('x');
        fs::write(&file, serde_json::to_vec(&wrong).unwrap()).unwrap();
        let error = load(&config, &package.identity).err().unwrap();
        assert!(format!("{error:#}").contains("sovereignty/1"));
        fs::write(&file, b"corrupt").unwrap();
        assert!(load(&config, &package.identity).is_err());
        assert!(persist(&config, &package).is_err());
        fs::remove_file(&file).unwrap();
        assert!(load(&config, &package.identity).is_err());
        fs::write(&file, original).unwrap();
        assert!(load(&config, &package.identity).unwrap() == *package);
    });
    fs::remove_dir_all(root).unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
