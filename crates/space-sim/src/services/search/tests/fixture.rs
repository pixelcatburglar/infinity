//! Durable search subjects reuse the shared account/character/corporation fixture.
//! SQL here authors player names and deletion state, not partial transactions.
//! Startup SDE remains unmodified; no synthetic service or static database is used.
use crate::db::Db;
use crate::services::tests::fixture as shared;
use infinity_storage::dao;

pub(super) struct Contacts {
    pub owner: shared::Fixture,
    pub character: shared::Fixture,
    pub corporation: i64,
    pub alliance: i64,
    pub token: String,
    pub name: String,
    pub alias: String,
    decoys: Vec<shared::Fixture>,
}
impl Contacts {
    pub async fn create(db: &Db) -> Self {
        let owner = shared::create(db).await.unwrap();
        let character = shared::create(db).await.unwrap();
        let token = format!("search{}",owner.character);
        let name = format!("Aurora Beacon Vault {token}");
        let alias = format!("S{}", owner.character);
        let sde = crate::tests::shared_sde(db).await;
        let station = sde.map.stations().next().unwrap().station_id;
        let corporation = shared::create_corporation(db,owner.character,station).await.unwrap();
        let alliance = dao::alliances::create(db,&name,&alias,"","",corporation,owner.character,1).await.unwrap();
        db.execute("UPDATE game.characters SET name=$2 WHERE character_id=$1", &[&character.character,&name]).await.unwrap();
        db.execute("UPDATE game.corporations SET name=$2,ticker=$3 WHERE corporation_id=$1", &[&corporation,&name,&alias]).await.unwrap();
        let mut decoys = Vec::new();
        for label in ["100XYBeacon", "100%XBeacon"] {
            let decoy = shared::create(db).await.unwrap();
            let name = format!("{label} {token}");
            db.execute("UPDATE game.characters SET name=$2 WHERE character_id=$1", &[&decoy.character,&name]).await.unwrap();
            decoys.push(decoy);
        }
        Self { owner, character, corporation, alliance, token, name, alias, decoys }
    }
    pub async fn rename(&self, db: &Db, name: &str) {
        db.execute("UPDATE game.characters SET name=$2 WHERE character_id=$1", &[&self.character.character,&name]).await.unwrap();
        db.execute("UPDATE game.corporations SET name=$2 WHERE corporation_id=$1", &[&self.corporation,&name]).await.unwrap();
        db.execute("UPDATE game.alliances SET name=$2 WHERE alliance_id=$1", &[&self.alliance,&name]).await.unwrap();
    }
    pub async fn delete(&self, db: &Db) {
        db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1", &[&self.character.character]).await.unwrap();
        db.execute("UPDATE game.corporations SET deleted=true WHERE corporation_id=$1", &[&self.corporation]).await.unwrap();
        dao::alliances::close_alliance(db,self.alliance).await.unwrap();
    }
    pub async fn cleanup(self, db: &Db) {
        db.execute("DELETE FROM game.alliances WHERE alliance_id=$1", &[&self.alliance]).await.unwrap();
        shared::cleanup_corporation(db,self.corporation,&[],0).await.unwrap();
        shared::cleanup(db,self.character).await.unwrap();
        for decoy in self.decoys { shared::cleanup(db,decoy).await.unwrap(); }
        shared::cleanup(db,self.owner).await.unwrap();
    }
}

/// Author a full page of nonmatches before the later matching candidates. Both
/// batches have valid accounts/ancestry, with names and IDs retained as the oracle.
pub(super) async fn candidates(db: &Db, owner: shared::Fixture, prefix: &str, count: i64) -> Vec<i64> {
    let sde = crate::tests::shared_sde(db).await;
    let location = shared::default_location(&sde);
    db.query("INSERT INTO game.characters (user_id,name,race_id,bloodline_id,gender_id,corporation_id,solar_system_id,constellation_id,region_id) SELECT $1,$2 || ' ' || n::text,1,1,1,1,$4,$5,$6 FROM generate_series(1,$3::bigint) AS n RETURNING character_id", &[&owner.account,&prefix,&count,&location.system,&location.constellation,&location.region]).await.unwrap()
        .into_iter().map(|row|row.get("character_id")).collect()
}
