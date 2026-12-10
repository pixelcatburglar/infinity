//! Independent GM chat mute statements for `xmppchatclient/xmppchatsvc.py`.
//! Uses `game.chat_gm_mutes`; callers own authorization, scheduling and effects.
//! Ordinary channel restrictions are not modified here.

use crate::Executor;

pub async fn active(ex: &(impl Executor + ?Sized), channel: &str, id: i64, now: i64) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.chat_gm_mutes WHERE channel_name = $1 AND character_id = $2 AND expires_at > $3", &[&channel, &id, &now]).await?.is_some())
}

pub async fn upsert(ex: &(impl Executor + ?Sized), channel: &str, id: i64, expires_at: i64, actor_id: i64, reason: &str) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.chat_gm_mutes (channel_name, character_id, expires_at, actor_id, reason) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (channel_name, character_id) DO UPDATE SET expires_at = EXCLUDED.expires_at, actor_id = EXCLUDED.actor_id, reason = EXCLUDED.reason", &[&channel, &id, &expires_at, &actor_id, &reason]).await?;
    Ok(())
}

pub async fn remove(ex: &(impl Executor + ?Sized), channel: &str, id: i64) -> Result<(), crate::Error> {
    ex.execute("DELETE FROM game.chat_gm_mutes WHERE channel_name = $1 AND character_id = $2", &[&channel, &id]).await?;
    Ok(())
}

pub async fn expire(ex: &(impl Executor + ?Sized), channel: &str, id: i64, now: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("DELETE FROM game.chat_gm_mutes WHERE channel_name = $1 AND character_id = $2 AND expires_at <= $3", &[&channel, &id, &now]).await? != 0)
}
