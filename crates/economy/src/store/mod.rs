//! Store quotes, PLEX purchases, redeeming and daily reward settlement.
//! Mirrors VGS and redeem clients using account, purchase, token and reward tables.
//! Sender capture and dispatch are supplied by the real upper Outbox capability.
pub mod purchasing;
pub mod redeeming;
pub mod catalogue;
pub mod seasonal;
use infinity_core::time::{filetime_now, unix_seconds_from_filetime};
use infinity_service::outbox::Notifications;

pub trait StoreNotices: Notifications {
    type Sender: Clone + Send + Sync;
    fn redeeming_account(&mut self, recipient: i64);
    fn redeeming_sender(&mut self, sender: Self::Sender);
}
use marshal::Value;
/// Client currency code from `vgs/common/const.py`: `PLX_CURRENCY`.
pub const PLX: &str = "PLX";

/// Server redeem-label policy: the vgs store localization label identifies purchases.
pub const TOKEN_LABEL: &str = "UI/VirtualGoodsStore/StoreName";


pub fn s(v: &str) -> Value {
    Value::unicode(v)
}


/// `YYYY-MM-DDTHH:MM:SSZ` of the current daily period's start.
pub fn period_start() -> String {
    period_start_at(unix_seconds_from_filetime(filetime_now()), &infinity_config::game().store.daily_turnover_utc)
}

pub fn period_start_at(now: i64, turnover: &str) -> String {
    let mut parts = turnover.split(':').map(|part| part.parse::<i64>().expect("validated UTC turnover"));
    let offset = parts.next().unwrap() * infinity_core::consts::SECONDS_PER_HOUR
        + parts.next().unwrap() * infinity_core::consts::SECONDS_PER_MINUTE + parts.next().unwrap();
    let day = (now - offset).div_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{turnover}Z")
}



#[cfg(test)] mod tests;
