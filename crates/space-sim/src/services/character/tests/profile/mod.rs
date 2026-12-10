//! Root-dispatch profile scenarios and shared real fixture selection.
//! Mirrors the character sheet, notebook and character creation clients against
//! game character/profile tables. No mock services or GUI emulation are used.
mod capture;
mod bio_notes;
mod rename;
mod recustomization;

use crate::{client::Client, services::tests::fixture};
use marshal::Value;

async fn selected(db: &crate::db::Db, f: fixture::Fixture) -> (Client, tokio::net::TcpStream) {
    let (mut c, peer) = crate::services::tests::client(db.clone(), f.character).await;
    c.login.user_id = f.account;
    c.session.apply(vec![("userid", Value::Int(f.account))]);
    (c, peer)
}

async fn cleanup(db: &crate::db::Db, fixtures: &[fixture::Fixture]) {
    let rows = fixture::capture_fixture_rows(db, fixtures, &[]).await.unwrap();
    for f in fixtures {
        db.execute("DELETE FROM game.owner_notes WHERE owner_id=$1", &[&f.character]).await.unwrap();
        fixture::cleanup(db, *f).await.unwrap();
        assert_eq!(db.query_one("SELECT count(*) AS count FROM game.owner_notes WHERE owner_id=$1", &[&f.character]).await.unwrap().get::<_,i64>("count"), 0);
    }
    fixture::assert_fixture_removed(db, &rows).await.unwrap();
}
