//! Parsed corporation vote parameters and Unicode from the client proposal form.
use super::*;

#[test]
fn proposal_options_preserve_numeric_parameters_and_unicode() {
    let kwargs = Value::Dict(vec![]);
    for (kind, yes, no, parameter, parameter1, parameter2) in [
        (0, "SomeoneForCEO", "DontChangeCEO", 91, None, None),
        (2, "CreateShares", "DoNotCreateShares", 25, None, None),
        (3, "ExpelFromCorporation", "DontExpelFromCorporation", 92, None, None),
        (5, "LockdownItem", "DontLockdownItem", 1_000_000_000_001, Some(12), Some(34)),
        (6, "UnlockItem", "DontUnlockItem", 1_000_000_000_001, Some(12), Some(34)),
    ] {
        let descriptor = |label: &str| Value::tuple([Value::str(format!("UI/Corporations/CorporationWindow/Politics/{label}"))]);
        let optional = |value: Option<i64>| value.map(Value::Int).unwrap_or(Value::None);
        let args = [
            Value::unicode("\u{63d0}\u{6848}"), Value::unicode("\u{8bf4}\u{660e}"), Value::Int(kind),
            Value::tuple([descriptor(yes), descriptor(no), Value::Int(parameter), optional(parameter1), optional(parameter2)]),
            Value::Int(1),
        ];
        let call = Call { request: None, service: "voteManager", method: "InsertVoteCase", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
        let request = parse(&call, 91).unwrap();
        assert_eq!(request.title, "\u{63d0}\u{6848}");
        assert_eq!(request.description, "\u{8bf4}\u{660e}");
        assert_eq!(request.vote_type, kind);
        assert_eq!(request.options.len(), 2);
        for (index, expected) in [parameter, 0].into_iter().enumerate() {
            let option = &request.options[index];
            assert_eq!(option.option_id, index as i32);
            assert_eq!((option.parameter, option.parameter1, option.parameter2), (Some(expected), parameter1, parameter2));
            assert!(!option.text.is_empty());
        }
    }
}
