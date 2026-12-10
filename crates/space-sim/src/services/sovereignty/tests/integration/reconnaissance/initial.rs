//! Complete pre-claim alliance policy for the long joint scene only.
//! This is an already-effective initial world, not a prime-hour-change test.
use super::super::fixture::Fixture;
use infinity_storage::dao::sovereignty::policy::{self,PolicyRow};
use infinity_core::{consts::{FILETIME_DAY,FILETIME_HOUR},time::{filetime_day_start,filetime_now}};

pub(super) async fn policy(f:&Fixture) {
    let now=filetime_now();
    let utc_hour=(now.rem_euclid(FILETIME_DAY))/FILETIME_HOUR;
    let pin=crate::lua::content_policy("sovereignty").unwrap();
    let (minimum_prime,maximum_prime)=pin.prime_bounds().unwrap();
    let selected_prime=utc_hour.clamp(minimum_prime,maximum_prime);
    let version=pin.version().to_owned();
    let alliance=f.ids.alliances[0];
    assert!(policy::read(&f.resources.db,alliance).await.unwrap().is_none(),"initial policy must precede every claim");
    assert!(infinity_storage::dao::sovereignty::systems::for_alliance(&f.resources.db,alliance).await.unwrap().is_empty());
    let row=f.resources.db.transaction(|tx,_:&mut ()| {
        Box::pin(async move {
            let empty=policy::lock(tx,alliance).await?;
            let row=PolicyRow {alliance_id:alliance,current_capital_system:None,last_capital_changed_at:None,
                capital_lost_at:None,capital_change_not_before:None,revision:empty.revision,
                pending_capital_system:None,pending_capital_epoch:None,pending_effective_at:None,pending_content_version:None,
                current_prime_hour:Some(selected_prime),pending_prime_hour:None,prime_valid_after:None,prime_content_version:None};
            assert!(policy::replace(tx,empty.revision,&row).await?);
            let mut saved=row;saved.revision+=1;
            crate::services::sovereignty::windows::schedule(tx,&saved,now).await.map_err(|error|infinity_storage::Error::Progress(anyhow::anyhow!("initial-world window schedule: {error:?}")))?;
            Ok::<_,infinity_storage::Error>(saved)
        })
    },|row,()|async move{Ok(row)}).await.unwrap();
    assert_eq!(policy::read(&f.resources.db,alliance).await.unwrap(),Some(row.clone()));
    eprintln!("recon initial-world receipt {}",serde_json::json!({"initial_world":true,"prime_change_process_covered":false,
        "created_at":now,"utc_hour":utc_hour,"selected_legal_prime_hour":selected_prime,
        "published_prime_bounds":{"min":minimum_prime,"max":maximum_prime},
        "window_sufficiency_proven":false,"day":filetime_day_start(now),"content_version":version,
        "policy":{"alliance_id":row.alliance_id,"current_capital_system":row.current_capital_system,
            "last_capital_changed_at":row.last_capital_changed_at,"capital_lost_at":row.capital_lost_at,
            "capital_change_not_before":row.capital_change_not_before,"revision":row.revision,
            "pending_capital_system":row.pending_capital_system,"pending_capital_epoch":row.pending_capital_epoch,
            "pending_effective_at":row.pending_effective_at,"pending_content_version":row.pending_content_version,
            "current_prime_hour":row.current_prime_hour,"pending_prime_hour":row.pending_prime_hour,
            "prime_valid_after":row.prime_valid_after,"prime_content_version":row.prime_content_version}}));
}
