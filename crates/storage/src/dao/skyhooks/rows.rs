//! Typed persistent skyhook rows; no wire encoding or ownership policy.
use tokio_postgres::Row;
#[derive(Clone, Debug)]
pub struct SkyhookRow {
    pub item_id: i64,
    pub silo_id: Option<i64>,
    pub system_id: i64,
    pub planet_id: i64,
    pub corporation_id: i64,
    pub alliance_id: Option<i64>,
    pub take_acl: Option<i64>,
    pub active: bool,
    pub state: String,
    pub revision: i64,
    pub content_version: String,
    pub definitions_version: String,
    pub settled_at: i64,
    pub deployed_at: i64,
    pub activation_at: Option<i64>,
    pub reinforced_until: Option<i64>,
    pub repair_at: Option<i64>,
    pub window_start: Option<i64>,
    pub window_end: Option<i64>,
    pub window_generation: i64,
    pub window_announced: bool,
    pub window_open: bool,
    pub link_character: Option<i64>,
    pub link_ship: Option<i64>,
    pub link_started: Option<i64>,
    pub link_complete: Option<i64>,
    pub link_alerts: i64,
    pub shield: f64,
    pub armor: f64,
    pub hull: f64,
    pub silo_shield: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}
impl SkyhookRow {
    pub(super) fn from_row(r: &Row) -> Self {
        Self {
            item_id: r.get("item_id"),
            silo_id: r.get("silo_id"),
            system_id: r.get("system_id"),
            planet_id: r.get("planet_id"),
            corporation_id: r.get("corporation_id"),
            alliance_id: r.get("alliance_id"),
            take_acl: r.get("take_acl"),
            active: r.get("active"),
            state: r.get("state"),
            revision: r.get("revision"),
            content_version: r.get("content_version"),
            definitions_version: r.get("definitions_version"),
            settled_at: r.get("settled_at"),
            deployed_at: r.get("deployed_at"),
            activation_at: r.get("activation_at"),
            reinforced_until: r.get("reinforced_until"),
            repair_at: r.get("repair_at"),
            window_start: r.get("window_start"),
            window_end: r.get("window_end"),
            window_generation: r.get("window_generation"),
            window_announced: r.get("window_announced"),
            window_open: r.get("window_open"),
            link_character: r.get("link_character"),
            link_ship: r.get("link_ship"),
            link_started: r.get("link_started"),
            link_complete: r.get("link_complete"),
            link_alerts: r.get("link_alerts"),
            shield: r.get("shield"),
            armor: r.get("armor"),
            hull: r.get("hull"),
            silo_shield: r.get("silo_shield"),
            x: r.get("x"),
            y: r.get("y"),
            z: r.get("z"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StockRow { pub item_id:i64, pub type_id:i64, pub secure:i64, pub surplus:i64, pub phase:i64, pub split_phase:i64, pub credit_num:i64, pub credit_den:i64, pub secure_credit_num:i64, pub secure_credit_den:i64 }
impl StockRow {
    pub(super) fn from_row(r:&Row)->Self { Self {item_id:r.get("item_id"),type_id:r.get("type_id"),secure:r.get("secure"),surplus:r.get("surplus"),phase:r.get("phase"),split_phase:r.get("split_phase"),credit_num:r.get("credit_num"),credit_den:r.get("credit_den"),secure_credit_num:r.get("secure_credit_num"),secure_credit_den:r.get("secure_credit_den")} }
}
#[derive(Clone, Debug)]
pub struct SettingsRow { pub item_id:i64, pub reinforce_hour:i64, pub tax_rates:[Option<f64>;7], pub standing:f64, pub allow_alliance:bool, pub allow_standings:bool, pub take_acl:Option<i64> }
impl SettingsRow {
    pub(super) fn from_row(r:&Row)->Self { Self { item_id:r.get("item_id"),reinforce_hour:r.get("reinforce_hour"),tax_rates:[r.get("tax_corporation"),r.get("tax_alliance"),r.get("tax_horrible"),r.get("tax_bad"),r.get("tax_neutral"),r.get("tax_good"),r.get("tax_high")],standing:r.get("standing"),allow_alliance:r.get("allow_alliance"),allow_standings:r.get("allow_standings"),take_acl:r.get("take_acl") } }
}
