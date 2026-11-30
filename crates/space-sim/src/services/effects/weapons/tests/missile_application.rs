use super::*;

#[test]
fn missile_application_vectors() {
    // Scourge Light: sig_f=35/40=.875; vel_f=(.875*170/400)^.604 ≈ .550.
    let expected = (0.875_f64 * 170.0 / 400.0).powf(0.604);
    assert!((missile_applied(35.0, 400.0, 40.0, 170.0, 0.604) - expected).abs() < 1e-12);
    assert!((expected - 0.550).abs() < 0.001);
    assert_eq!(missile_applied(35.0, 0.0, 40.0, 170.0, 0.604), 0.875);
    assert_eq!(missile_applied(35.0, 400.0, 40.0, 0.0, 0.604), 0.875);
    assert_eq!(missile_reduction_exponent(5.5, 5.5), Some(1.0));
    assert!((missile_reduction_exponent(3.0, 9.0).unwrap() - 0.5).abs() < 1e-12);
    assert_eq!(missile_reduction_exponent(0.0, 5.5), None);
    assert_eq!(missile_reduction_exponent(3.0, 1.0), None);
}
