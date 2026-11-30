use super::{Db, SecurityFact, SecurityOwner, SecurityWrite, gate_of, unavailable}; use infinity_service::call::{CallError, db_err};
use std::sync::Arc;

impl SecurityWrite {
    pub(crate) fn character(&self) -> i64 { self.fact.character() }
}

impl SecurityOwner {
    pub(crate) async fn acquire(character: i64) -> Result<Self, CallError> {
        let mut gate = gate_of(character).lock_owned().await;
        let (fact, odd) = match gate.reserve() {
            Some(odd) => {
                let fact = match gate.security.upgrade() {
                    Some(fact) => {
                        if !fact.begin(odd) {
                            fact.seal(odd);
                            return Err(unavailable());
                        }
                        fact
                    }
                    None => SecurityFact::new_writer(character, odd).ok_or_else(unavailable)?,
                };
                gate.install(&fact);
                (fact, odd)
            }
            None => return Err(unavailable()),
        };
        Ok(Self { _gate: gate, fact, odd, proved: false })
    }

    pub(crate) fn writer(&self) -> SecurityWrite {
        SecurityWrite { fact: self.fact.clone() }
    }

    pub(crate) fn fact(&self) -> Arc<SecurityFact> { self.fact.clone() }

    pub(crate) fn publish(mut self, value: f64) -> bool {
        let stored = self.fact.publish(self.odd, value);
        self.proved = stored;
        stored
    }

    pub(crate) fn seal(self) {}

    pub(crate) async fn prove(mut self, db: &Db) -> Result<f64, CallError> {
        let character = self.fact.character();
        let proved = db.transaction(|tx, _: &mut ()| Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(db_err)?;
            infinity_storage::dao::characters::crimewatch::security(tx, character).await.map_err(db_err)?
                .filter(|(value, deleted)| value.is_finite() && !deleted)
                .map(|(value, _)| value)
                .ok_or_else(unavailable)
        }), |value, ()| async move { Ok::<f64, CallError>(value) }).await;
        match proved {
            Ok(value) => {
                let stored = self.fact.publish(self.odd, value);
                self.proved = stored;
                stored.then_some(value).ok_or_else(unavailable)
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for SecurityOwner {
    fn drop(&mut self) {
        if !self.proved { self.fact.seal(self.odd); }
    }
}

