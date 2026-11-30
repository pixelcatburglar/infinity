//! Immutable typed physical-loss outcome sealed into `game.killmails.physical_loss`
//! at the end of the loss transaction: the original source binding, the pinned
//! policy identity, the initial debris root and deadline, the recovery group,
//! the real insurance and bounty disposition and the piloted replacement or
//! unpiloted none. The row proves the whole atomic settlement once; it is never
//! updated afterwards and carries no inventory beforeimage, price table, random
//! samples, rights copy or publish cursor. `physical_loss IS NULL` is preexisting
//! or pre-cutover data, never evidence of the new protocol completing.
//! Transactions, report authorization, retries and World are caller concerns.

use serde::{Deserialize, Serialize};
use crate::Executor;

/// The durable identity of the original physical source inside the outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceBinding {
    /// `piloted_ship` or `unpiloted_ship`; drones never enter this protocol.
    pub kind: SourceKind,
    /// The real victim owner (pilot or unpiloted ship owner).
    pub owner: i64,
    pub ship_type: i32,
    pub system: i64,
    pub lethal_at: i64,
    pub position: [f64; 3],
    /// The assembled-hull incarnation at the lethal instant; the same item ID
    /// on a later incarnation is a different source and never matches.
    pub assembly: Option<i64>,
    pub incarnation: [u8; 16],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    PilotedShip,
    UnpilotedShip,
}

/// The first debris root and its absolute deadline produced by the loss;
/// `None` represents a loss with no physical debris outcome.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebrisOutcome {
    pub root: i64,
    pub expires_at: i64,
}

/// Where the replacement hull was placed for a committed piloted loss.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Replacement {
    Space { ship: i64 },
    Home { ship: i64, station: i64, system: i64, constellation: i64, region: i64 },
    Fleet { ship: i64, carrier_ship_id: i64, capsule_id: i64, solar_system_id: i64, x: f64, y: f64, z: f64 },
    /// An unpiloted source has no replacement hull.
    None,
}

/// The actual insurance disposition of the root contract.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Insurance {
    /// Contract rows were voided only: every unpiloted source and every
    /// nested hull, and a piloted hull without an active contract.
    Void,
    /// The piloted root contract paid out to its owner.
    Paid { owner: i64, amount: infinity_core::isk::IskAmount },
}

/// The player-bounty disposition decided inside the loss transaction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bounty {
    /// No bounty job was scheduled: an unpiloted source or a victim with no
    /// final blow candidate.
    NotScheduled,
    /// A `bounty-payout` job keyed by this report's kill ID was scheduled
    /// against the permanently destroyed value only.
    Scheduled { destroyed_value: f64 },
}

/// The complete sealed settlement of one original source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalLoss {
    pub source: SourceBinding,
    pub policy_namespace: String,
    pub policy_version: String,
    pub policy_fingerprint: [u8; 32],
    pub debris: Option<DebrisOutcome>,
    pub recovery_group: Option<i64>,
    pub replacement: Replacement,
    pub insurance: Insurance,
    pub bounty: Bounty,
}

/// A source's report row, whose physical outcome may not yet be sealed.
pub struct OutcomeRow {
    pub outcome: Option<PhysicalLoss>,
}
impl OutcomeRow {
    fn from_row(row: &tokio_postgres::Row) -> Result<Self, crate::Error> {
        let payload: Option<String> = row.get("physical_loss");
        Ok(Self {
            outcome: payload.map(|value| serde_json::from_str(&value)).transpose().map_err(|error| crate::Error::Progress(error.into()))?,
        })
    }
}


/// Seal the immutable outcome into the report row written earlier in the same
/// transaction; `false` means the row is missing or already sealed, which the
/// caller turns into an invariant error rather than rewriting a terminal fact.
pub async fn seal(ex: &(impl Executor + ?Sized), kill_id: i64, outcome: &PhysicalLoss) -> Result<bool, crate::Error> {
    let payload = serde_json::to_string(outcome).map_err(|error| crate::Error::Progress(error.into()))?;
    Ok(ex.execute("UPDATE game.killmails SET physical_loss = $2::text::jsonb WHERE kill_id = $1 AND physical_loss IS NULL", &[&kill_id, &payload]).await? == 1)
}

/// The report bound to one original source item, with its sealed outcome when
/// the new protocol wrote it. `victim_item_id` is the unique source identity
/// for both ordinary and unpiloted-asset reports.
pub async fn of_source(ex: &(impl Executor + ?Sized), source_item: i64) -> Result<Option<OutcomeRow>, crate::Error> {
    ex.query_opt("SELECT physical_loss::text AS physical_loss FROM game.killmails WHERE victim_item_id = $1", &[&source_item]).await?
        .map(|row| OutcomeRow::from_row(&row)).transpose()
}
