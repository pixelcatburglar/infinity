//! Retail catalogue acceptance and checked-reader refusal; no copied content.
use super::*;

#[test]
fn retail_title_catalogue_is_verified_and_checkpoint_is_identical() {
    let file = crate::retail::cdn("titles").unwrap();
    // The unchanged retail capture predates the newer client's CHTI schema
    // identifier; do not infer the served format from generated bindings.
    assert_eq!(&file.data[4..8], b"TITL");
    let expected_crc = crate::cdn::crc32(file.data);
    let expected_version = file.version;
    let catalogue = Titles::load(file).unwrap();
    assert!(catalogue.iter().next().is_some());
    for (id, name) in catalogue.iter() { assert!(catalogue.contains(id)); assert!(!name.is_empty()); }
    assert_eq!(catalogue.checkpoint_metadata().version, expected_version);
    assert_eq!(catalogue.checkpoint_metadata().crc, expected_crc);
    // An intact identifier alone is not sufficient: root/vector verification
    // must reject a truncated file before any table accessor is used.
    let file = crate::retail::cdn("titles").unwrap();
    assert!(Titles::load(crate::retail::CdnFile { data: &file.data[..8], version: file.version }).is_err());
}
