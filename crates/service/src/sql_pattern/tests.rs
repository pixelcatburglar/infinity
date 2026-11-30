use super::matches_pattern;

#[test]
fn sql_like_patterns_match_unicode_wildcards_and_escapes() {
    let cases = [
        ("", "", true),
        ("", "%", true),
        ("", "_", false),
        ("a", "", false),
        ("\u{661f}\u{8239}", "__", true),
        ("\u{661f}\u{8239}", "_", false),
        ("\u{5de1}\u{6d0b}\u{8230}", "%\u{6d0b}%", true),
        ("abc", "a_c", true),
        ("ac", "a_c", false),
        ("a%b", r"a\%b", true),
        ("axxb", r"a\%b", false),
        ("a_b", r"a\_b", true),
        ("axb", r"a\_b", false),
        (r"a\b", r"a\\b", true),
        ("ab", r"a\\b", false),
        ("ababc", "%ab%c", true),
        ("ababa", "%ab%c", false),
        ("\u{661f}\u{8239}\u{661f}\u{8230}", "%\u{661f}\u{8230}", true),
        ("\u{661f}\u{8239}\u{661f}\u{8230}", "%\u{661f}\u{8239}\u{8230}", false),
        ("\u{661f}\u{8239}%\u{8230}", "%\u{8239}\\%_", true),
        ("a%b%", r"%\%b%", true),
        ("abc%", r"%c\%", true),
        ("abc", r"%c\%", false),
        ("mordu’s special warfare unit operative", "%mordu’s%", true),
        ("♦ venture", "_ venture", true),
        ("salvation angel´s shipment", "%angel´s%", true),
        ("greater good \u{2013} distasteful matters (2 of 5)", "%good _ distasteful%", true),
        ("the sarum prime system \u{2013} planet iii: \u{201c}mekhios\u{201d} graveyard", "%\u{201c}mekhios\u{201d}%", true),
        ("istanbul", "i%", true),
        ("i\u{307}stanbul", "i_stanbul", true),
        (r"a\", r"a\", false),
    ];
    for (name, pattern, expected) in cases {
        assert_eq!(matches_pattern(name, pattern), expected, "name={name:?}, pattern={pattern:?}");
    }
}

#[test]
fn literal_contains_and_general_patterns_preserve_like_semantics() {
    let cases = [
        ("\u{5de1}\u{6d0b}\u{8230}", "%\u{6d0b}%", true),
        ("\u{5de1}\u{6d0b}\u{8230}", "%\u{661f}%", false),
        ("", "%%", true),
        ("\u{661f}\u{8239}", "%%", true),
        ("\u{661f}\u{8239}", "%\u{661f}_\u{ff05}%", false),
        ("\u{661f}\u{8239}\u{8230}", "%\u{661f}_\u{8230}%", true),
        ("\u{661f}\u{7532}\u{8230}", "%\u{661f}%\u{8230}%", true),
        ("\u{661f}%\u{8230}", "%\u{661f}\\%\u{8230}%", true),
        ("\u{661f}\u{7532}\u{8230}", "%\u{661f}\\%\u{8230}%", false),
        ("\u{661f}\\\u{8230}", "%\u{661f}\\\\\u{8230}%", true),
        ("\u{661f}\u{8230}", "%\u{661f}\\\\\u{8230}%", false),
    ];
    for (name, pattern, expected) in cases {
        assert_eq!(matches_pattern(name, pattern), expected, "name={name:?}, pattern={pattern:?}");
    }
}
