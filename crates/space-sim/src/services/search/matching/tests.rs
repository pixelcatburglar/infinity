use super::*;

#[test]
fn player_search_modes_keep_word_order_and_full_name_distinct() {
    let name = "  Alpha Beta Gamma  ";
    assert!(Matcher::new("ga al", PARTIAL_TERMS, false).matches(name));
    assert!(!Matcher::new("pha", PARTIAL_TERMS, false).matches(name));
    assert!(Matcher::new("gamma alpha", EXACT_TERMS, false).matches(name));
    assert!(!Matcher::new("alp", EXACT_TERMS, false).matches(name));
    assert!(Matcher::new("BETA gamma", EXACT_PHRASE, false).matches(name));
    assert!(!Matcher::new("alpha gamma", EXACT_PHRASE, false).matches(name));
    assert!(Matcher::new(" alpha beta gamma ", EXACT_PHRASE_ONLY, false).matches(name));
    assert!(!Matcher::new("alpha  beta gamma", EXACT_PHRASE_ONLY, false).matches(name));
    let greek = "\u{39f}\u{3a3}";
    assert!(Matcher::new(greek, EXACT_PHRASE_ONLY, false).matches(greek));
    assert!(Matcher::new(greek, EXACT_PHRASE_ONLY, false).matches("\u{3bf}\u{3c3}"));
}

#[test]
fn literal_names_and_legacy_tickers_do_not_become_wildcards() {
    for mode in [PARTIAL_TERMS, EXACT_TERMS, EXACT_PHRASE, EXACT_PHRASE_ONLY] {
        let matcher = Matcher::new("\u{8d27}\u{8fd0}%_", mode, false);
        assert!(matcher.matches("\u{8d27}\u{8fd0}%_"));
        assert!(!matcher.matches("\u{8d27}\u{8fd0}AA"));
    }
    let ticker = Matcher::new(" A_B% ", LEGACY_ALT_NAME, true);
    assert!(ticker.only_alt_name());
    assert!(ticker.matches("a_b%"));
    assert!(!ticker.matches("aXb%"));
    assert!(!ticker.matches("a_b% holdings"));
}
