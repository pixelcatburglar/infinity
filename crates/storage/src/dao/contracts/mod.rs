//! Contract lifecycle, list, report, item, bid and status persistence for contractProxy.
//! The owning service supports `eve/client/script/ui/shared/neocom/contracts`.
//! Sources include game contracts, contract items, bids and items; static enrichment belongs to services.
//! Policy, transactions and notifications remain with callers.

pub mod lifecycle;
pub mod query;
pub mod reports;
pub mod shared;

pub struct Contract {
    pub id: i64,
    pub kind: i32,
    pub issuer: i64,
    pub issuer_corp: i64,
    pub for_corp: bool,
    pub issuer_wallet_key: i32,
    pub acceptor_wallet_key: i32,
    pub issuer_hangar_flag: i32,
    pub issuer_source_location: i64,
    pub assignee: i64,
    pub acceptor: i64,
    pub start: i64,
    pub end: i64,
    pub price: f64,
    pub reward: f64,
    pub collateral: f64,
    pub paid_deposit: f64,
    pub auction_tax_rate: f64,
    pub auction_tax_maximum: f64,
    pub title: String,
    pub description: String,
    pub volume: f64,
    pub num_days: i32,
    pub status: i32,
    pub issued: i64,
    pub expires: i64,
    pub accepted: i64,
    pub completed: i64,
    pub package: Option<i64>,
}

pub(super) const CONTRACT_SELECT: &str = "SELECT c.contract_id, c.type, c.issuer_id, c.issuer_corp_id, c.assignee_id, c.acceptor_id,
        c.start_station_id, c.end_station_id, c.for_corp, c.issuer_wallet_key, c.acceptor_wallet_key,
        c.issuer_hangar_flag, c.issuer_source_location,
        c.price, c.reward, c.collateral, c.paid_deposit, c.auction_tax_rate, c.auction_tax_maximum, c.title, c.description, c.volume, c.num_days, c.status,
        c.date_issued, c.date_expired, c.date_accepted, c.date_completed, c.package_id
    FROM game.contracts c";

impl Contract {
    pub(super) fn from_row(r: &tokio_postgres::Row) -> Self {
        Self {
            id: r.get("contract_id"), kind: r.get("type"), issuer: r.get("issuer_id"),
            issuer_corp: r.get("issuer_corp_id"), assignee: r.get("assignee_id"), acceptor: r.get("acceptor_id"),
            for_corp: r.get("for_corp"), issuer_wallet_key: r.get("issuer_wallet_key"),
            acceptor_wallet_key: r.get("acceptor_wallet_key"), issuer_hangar_flag: r.get("issuer_hangar_flag"),
            issuer_source_location: r.get("issuer_source_location"),
            start: r.get("start_station_id"), end: r.get("end_station_id"),
            price: r.get("price"), reward: r.get("reward"), collateral: r.get("collateral"), title: r.get("title"),
            paid_deposit: r.get("paid_deposit"), auction_tax_rate: r.get("auction_tax_rate"),
            auction_tax_maximum: r.get("auction_tax_maximum"),
            description: r.get("description"), volume: r.get("volume"), num_days: r.get("num_days"), status: r.get("status"),
            issued: r.get("date_issued"), expires: r.get("date_expired"), accepted: r.get("date_accepted"),
            completed: r.get("date_completed"), package: r.get("package_id"),
        }
    }
}
