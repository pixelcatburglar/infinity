use super::*;
use parser::{Base, Request};

mod flows;

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

#[test]
fn transport_parser_accepts_destinations_and_refuses_invalid_or_ignored_input() {
    for words in [
        &["123"][..], &["me", "123"][..], &["Me", "123"][..],
        &["123", "noblock"][..], &["me", "123", "NoBlock"][..],
    ] {
        assert_eq!(parser::parse(&args(words)).unwrap(), Request { base: Base::Location("123".into()), offset: None });
    }
    for (words, base, offset) in [
        (&["me"][..], Base::Location("me".into()), None),
        (&["me", "me"][..], Base::Location("me".into()), None),
        (&["Jita"][..], Base::Location("Jita".into()), None),
        (&["Station", "Name"][..], Base::Location("Station Name".into()), None),
        (&["1", "-2", "3e6"][..], Base::Position([1.0, -2.0, 3e6]), None),
        (&["pos=1,-2,3"][..], Base::Position([1.0, -2.0, 3.0]), None),
        (&["offset=1,2,3"][..], Base::SelfPosition, Some([1.0, 2.0, 3.0])),
        (&["me", "123", "offset=1,2,3"][..], Base::Location("123".into()), Some([1.0, 2.0, 3.0])),
    ] {
        assert_eq!(parser::parse(&args(words)).unwrap(), Request { base, offset });
    }
    for prefix in ["bm=", "bm:", "bookmark=", "bookmark:"] {
        assert_eq!(parser::parse(&[format!("{prefix}123")]).unwrap().base, Base::Bookmark(123));
    }
    for words in [
        &[][..], &[""][..], &["0"][..], &["-5"][..], &["123", "456"][..],
        &["me", "123", "offset=5000"][..], &["me", "123", "noblock", "extra"][..],
        &["me", "123", "me"][..], &["noblock", "123"][..], &["me", "noblock", "123"][..],
        &["pos=NaN,0,0"][..], &["1", "inf", "3"][..], &["offset=1,2,3,4"][..],
        &["bm=0"][..], &["bookmark:not-an-id"][..], &["pos=1,2,3", "offset=1,2,3"][..],
    ] {
        assert!(parser::parse(&args(words)).is_err(), "{words:?}");
    }
}
