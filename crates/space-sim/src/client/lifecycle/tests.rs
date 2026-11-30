//! Real submit/withdraw races, completed through the request consumer and its
//! generation refusal or the closed reply channel. No database work is expected.
use super::*;
use std::sync::Barrier;

fn request() -> (TransportRequest, tokio::sync::oneshot::Receiver<Result<(), infinity_service::call::CallError>>) {
    let mut session = infinity_core::session::Session::new(1);
    session.apply(vec![("charid", marshal::Value::Int(1))]);
    let expected = infinity_core::session::OnlineSession::from_session(&session).unwrap();
    let (reply, receipt) = tokio::sync::oneshot::channel();
    (TransportRequest::Relocate { expected, destination: crate::services::ship::transport::Destination::Station(1), reply }, receipt)
}

async fn assert_generation_conflict(
    request: TransportRequest,
    receipt: tokio::sync::oneshot::Receiver<Result<(), infinity_service::call::CallError>>,
    client: &mut Client,
    registration: &Registration,
) {
    request.consume(client, registration).await;
    let error = receipt.await.unwrap().expect_err("another session generation cannot relocate this client");
    let infinity_service::call::CallError::User { dict, .. } = error else { panic!("real generation refusal expected") };
    assert!(dict.iter().any(|(key, value)| key == "notify"
        && value == &marshal::Value::unicode(infinity_core::messages::gm::GM_TRANSPORT_CONFLICT)));
}

#[tokio::test]
async fn racing_submit_and_withdraw_complete_or_refuse_real_request() {
    let mut fixture = crate::client::tests::PublicationFixture::new().await;
    let registration = crate::live_sessions::register(-9_000_071, false).unwrap();
    let owner = Arc::new(TransportOwner::default());
    let start = Arc::new(Barrier::new(2));
    let (request, receipt) = request();
    owner.offer();
    let submitter = {
        let owner = owner.clone();
        let start = start.clone();
        std::thread::spawn(move || {
            start.wait();
            owner.submit(request)
        })
    };
    let consumer = {
        let owner = owner.clone();
        std::thread::spawn(move || {
            start.wait();
            owner.withdraw()
        })
    };
    let accepted = submitter.join().unwrap();
    let withdrawn = consumer.join().unwrap();
    if accepted {
        assert_generation_conflict(withdrawn.expect("accepted payload must not be lost"),
            receipt, &mut fixture.client, &registration).await;
    } else {
        assert!(withdrawn.is_none(), "withdrawal won before request acceptance");
        assert!(receipt.await.is_err(), "refusal must release the waiting GM");
    }
    // Either race outcome must leave the next real idle request usable.
    owner.offer();
    let (request, receipt) = self::request();
    assert!(owner.submit(request));
    assert_generation_conflict(owner.withdraw().unwrap(),
        receipt, &mut fixture.client, &registration).await;
}

#[tokio::test]
async fn withdrawal_before_submit_refuses_and_closes_real_request_reply() {
    let owner = Arc::new(TransportOwner::default());
    let (request, receipt) = request();
    owner.offer();
    assert!(owner.withdraw().is_none());
    let submitter = {
        let owner = owner.clone();
        std::thread::spawn(move || owner.submit(request))
    };
    assert!(!submitter.join().unwrap());
    assert!(receipt.await.is_err(), "refused request must release the waiting GM");
    owner.offer();
    let (request, receipt) = self::request();
    assert!(owner.submit(request), "the next idle offer remains usable");
    drop(owner.withdraw());
    assert!(receipt.await.is_err(), "ordinary work withdraws an accepted racing request");
}
