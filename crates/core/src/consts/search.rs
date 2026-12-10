//! Universal-search protocol constants from `eve/common/script/search/const.py`.
//! These are client result types and match modes, not inventory group IDs.
//! No data lookup, runtime configuration or search state is maintained here.

/// `ResultType.agent`.
pub const AGENT: i64 = 1;
/// `ResultType.character`.
pub const CHARACTER: i64 = 2;
/// `ResultType.corporation`.
pub const CORPORATION: i64 = 3;
/// `ResultType.alliance`.
pub const ALLIANCE: i64 = 4;
/// `ResultType.faction`.
pub const FACTION: i64 = 5;
/// `ResultType.constellation`.
pub const CONSTELLATION: i64 = 6;
/// `ResultType.solar_system`.
pub const SOLAR_SYSTEM: i64 = 7;
/// `ResultType.region`.
pub const REGION: i64 = 8;
/// `ResultType.station`.
pub const STATION: i64 = 9;
/// `ResultType.item_type`.
pub const ITEM_TYPE: i64 = 10;
/// `ResultType.wormhole`.
pub const WORMHOLE: i64 = 11;
/// `ResultType.structure`; player structures are not modeled by search.
pub const STRUCTURE: i64 = 12;
/// `ResultType.structure_with_inlined_data`; not modeled by search.
pub const STRUCTURE_WITH_INLINED_DATA: i64 = 13;
/// All accepted client result types, including known unsupported structures.
pub const RESULT_TYPES: &[i64] = &[AGENT, CHARACTER, CORPORATION, ALLIANCE, FACTION,
    CONSTELLATION, SOLAR_SYSTEM, REGION, STATION, ITEM_TYPE, WORMHOLE,
    STRUCTURE, STRUCTURE_WITH_INLINED_DATA];
/// `MatchBy.partial_terms`.
pub const PARTIAL_TERMS: i64 = 0;
/// `MatchBy.exact_terms`.
pub const EXACT_TERMS: i64 = 1;
/// `MatchBy.exact_phrase`.
pub const EXACT_PHRASE: i64 = 2;
/// `MatchBy.exact_phrase_only`.
pub const EXACT_PHRASE_ONLY: i64 = 3;
/// `searchOld.py:__Search` uses this with `onlyAltName=True` for tickers.
pub const LEGACY_ALT_NAME: i64 = -1;
/// `max_result_count`: one shared cap after matching and deduplication.
pub const MAX_RESULT_COUNT: usize = 500;
/// `min_wildcard_length`.
pub const MIN_WILDCARD_LENGTH: usize = 3;
