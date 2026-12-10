//! Three bounded ordinary-Abyss scenarios using real startup content and player flows.
//! Raw RPC evidence is paired with independently frozen per-call expectations;
//! combat, inventory, loss, reconnect and restart assertions remain server evidence.
#[path="tests/capture.rs"]
mod capture;
#[path="tests/assertions.rs"]
mod assertions;
#[path="tests/fixture.rs"]
mod fixture;
#[path="tests/flow.rs"]
mod flow;
#[path="tests/success.rs"]
mod success;
#[path="tests/loss_offline.rs"]
mod loss_offline;
#[path="tests/evacuation.rs"]
mod evacuation;

#[tokio::test]
#[ignore = "requires dedicated real-SDE database, exclusive runner lock and ABYSSAL capture provenance"]
async fn three_modes_three_rooms_capture() {
    Box::pin(success::run()).await;
}

#[tokio::test]
#[ignore = "requires dedicated real-SDE database, exclusive runner lock and ABYSSAL capture provenance"]
async fn loss_offline_reconnect_capture() {
    Box::pin(loss_offline::run()).await;
}

#[tokio::test]
#[ignore = "requires real seed/restart process receipts and exclusive real-SDE database"]
async fn shutdown_crash_evacuation_capture() {
    Box::pin(evacuation::run()).await;
}
