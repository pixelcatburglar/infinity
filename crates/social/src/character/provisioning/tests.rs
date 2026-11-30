
#[test]
fn unsupported_ship_has_no_rookie_fit() {
    let fits = infinity_sde::rookie_fits::RookieFits::parse("[]", |_| None, |_| None, |_, _| 0.0,
        [], |_| false, 1, |_, _, _| false).unwrap();
    assert!(fits.get(-1).is_none());
}
