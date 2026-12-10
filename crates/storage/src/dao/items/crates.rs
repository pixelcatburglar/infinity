//! Durable ClaimLoot acknowledgements and exact request replay receipts for crate openings.
//! The owning service supplies authorization, transactions and notifications.

use crate::Executor;

#[derive(Clone, Copy)]
pub struct RewardReceipt {
    pub item_id: i64,
    pub character_id: i64,
    pub crate_type_id: i32,
    pub destination_location: i64,
    pub destination_flag: i32,
    pub opened_at: i64,
}

pub async fn insert(ex: &(impl Executor + ?Sized), receipt: RewardReceipt) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.crate_rewards (item_id, character_id, crate_type_id, destination_location, destination_flag, opened_at) VALUES ($1,$2,$3,$4,$5,$6)",
        &[&receipt.item_id, &receipt.character_id, &receipt.crate_type_id, &receipt.destination_location, &receipt.destination_flag, &receipt.opened_at]).await?;
    Ok(())
}

/// A receipt acknowledgement is deliberately independent of the reward row's lifetime.
/// Opened rewards may subsequently be consumed or merged, but their receipt remains
/// the durable authority for idempotent ClaimLoot acknowledgements.
pub async fn acknowledge(
    ex: &(impl Executor + ?Sized),
    item_id: i64,
    character_id: i64,
    destination_location: i64,
    destination_flag: i32,
    acknowledged_at: i64,
) -> Result<bool, crate::Error> {
    Ok(ex.query_opt(
        "UPDATE game.crate_rewards SET acknowledged_at = COALESCE(acknowledged_at, $5)
         WHERE item_id = $1 AND character_id = $2 AND destination_location = $3 AND destination_flag = $4
         RETURNING item_id",
        &[&item_id, &character_id, &destination_location, &destination_flag, &acknowledged_at],
    ).await?.is_some())
}

/// The exact request arguments and returned triples, independent of item lifetimes.
pub struct Opening {
    pub source_item_id: i64,
    pub amount: i32,
    pub stack_response: bool,
    pub selected: Option<i32>,
    pub rewards: Vec<(i64, i32, i64)>,
}

impl Opening {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        let item_ids: Vec<i64> = row.get("reward_item_ids");
        let type_ids: Vec<i32> = row.get("reward_type_ids");
        let quantities: Vec<i64> = row.get("reward_quantities");
        Self {
            source_item_id: row.get("source_item_id"),
            amount: row.get("amount"),
            stack_response: row.get("stack_response"),
            selected: row.get("selected_type_id"),
            rewards: item_ids.into_iter().zip(type_ids).zip(quantities)
                .map(|((item_id, type_id), quantity)| (item_id, type_id, quantity)).collect(),
        }
    }
}

/// Look up before loading the source item; the service compares all request arguments.
pub async fn lookup_opening(
    ex: &(impl Executor + ?Sized),
    character_id: i64,
    session_id: i64,
    call_id: i64,
) -> Result<Option<Opening>, crate::Error> {
    Ok(ex.query_opt(
        "SELECT source_item_id, amount::integer AS amount, stack_response,
                selected_type_id::integer AS selected_type_id, reward_item_ids,
                reward_type_ids::integer[] AS reward_type_ids, reward_quantities
         FROM game.crate_openings WHERE character_id = $1 AND session_id = $2 AND call_id = $3",
        &[&character_id, &session_id, &call_id],
    ).await?.as_ref().map(Opening::from_row))
}

/// Store in the same transaction as consumption and grants. A duplicate key rolls it back.
pub async fn store_opening(
    ex: &(impl Executor + ?Sized),
    character_id: i64,
    session_id: i64,
    call_id: i64,
    opening: &Opening,
) -> Result<(), crate::Error> {
    let item_ids: Vec<i64> = opening.rewards.iter().map(|reward| reward.0).collect();
    let type_ids: Vec<i64> = opening.rewards.iter().map(|reward| i64::from(reward.1)).collect();
    let quantities: Vec<i64> = opening.rewards.iter().map(|reward| reward.2).collect();
    let amount = i64::from(opening.amount);
    let selected = opening.selected.map(i64::from);
    ex.execute(
        "INSERT INTO game.crate_openings
         (character_id, session_id, call_id, source_item_id, amount, stack_response,
          selected_type_id, reward_item_ids, reward_type_ids, reward_quantities)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        &[&character_id, &session_id, &call_id, &opening.source_item_id, &amount,
          &opening.stack_response, &selected, &item_ids, &type_ids, &quantities],
    ).await?;
    Ok(())
}


/// Special entitlements survive deletion of their opened crate. Counts and grants
/// share the caller's transaction; pending entitlements retain their owner and station.
pub async fn authorize_special(ex: &(impl Executor + ?Sized), source: i64, character: i64, crate_type: i32, station: i64, kind: &str, reward: i64, amount: i64, now: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("INSERT INTO game.crate_special_rewards (source_item_id,character_id,crate_type_id,destination_location,reward_kind,reward_id,available,claimed,opened_at)
        VALUES ($1,$2,$3,$4,$5,$6,$7,0,$8)
        ON CONFLICT (source_item_id,reward_kind,reward_id) DO UPDATE SET available=game.crate_special_rewards.available+EXCLUDED.available,opened_at=EXCLUDED.opened_at,character_id=EXCLUDED.character_id,destination_location=EXCLUDED.destination_location
        WHERE game.crate_special_rewards.crate_type_id=EXCLUDED.crate_type_id AND (game.crate_special_rewards.available=0 OR (game.crate_special_rewards.character_id=EXCLUDED.character_id AND game.crate_special_rewards.destination_location=EXCLUDED.destination_location))",
        &[&source,&character,&crate_type,&station,&kind,&reward,&amount,&now]).await? == 1)
}

/// The conditional decrement is the single authority for a claim, including replay refusal.
pub async fn take_special(ex: &(impl Executor + ?Sized), source: i64, character: i64, station: i64, kind: &str, reward: i64, now: i64) -> Result<Option<i32>, crate::Error> {
    Ok(ex.query_opt("UPDATE game.crate_special_rewards SET available=available-1,claimed=claimed+1,claimed_at=$6
        WHERE source_item_id=$1 AND character_id=$2 AND destination_location=$3 AND reward_kind=$4 AND reward_id=$5 AND available>0
        AND EXISTS (SELECT 1 FROM game.characters WHERE character_id=$2 AND station_id=$3 AND NOT deleted) RETURNING crate_type_id",
        &[&source,&character,&station,&kind,&reward,&now]).await?.map(|row| row.get("crate_type_id")))
}

/// Transport identity is retained across subsequent opens of the same stack.
pub async fn record_special_claim(ex: &(impl Executor + ?Sized), character: i64, session: i64, call: i64, source: i64, kind: &str, reward: i64, now: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("INSERT INTO game.crate_special_claims (character_id,session_id,call_id,source_item_id,reward_kind,reward_id,claimed_at)
        VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING", &[&character,&session,&call,&source,&kind,&reward,&now]).await? == 1)
}
