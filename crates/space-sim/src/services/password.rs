//! Salted credentials shared by secure inventory and MUC channel passwords.
//! Protocol-specific length policy remains at each caller. Durable bytea values
//! use versioned PBKDF2-HMAC-SHA256; no plaintext or session grants live here.
use infinity_service::call::CallError;
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// PBKDF2-HMAC-SHA256, OWASP password-storage recommendation.
const ITERATIONS: u32 = 600_000;
/// Version 1: PBKDF2-HMAC-SHA256/600000 with a 128-bit salt.
const FORMAT: u8 = 1;
const HASH: usize = 32;
const SALT: usize = 16;

pub(crate) fn encoded_valid(encoded: &[u8]) -> bool {
    encoded.len() == 1 + SALT + HASH && encoded[0] == FORMAT
}

fn derive(password: &str, salt: &[u8]) -> [u8; HASH] {
    let mut output = [0; HASH];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, ITERATIONS, &mut output);
    output
}

pub(crate) async fn hash(password: String) -> Result<Vec<u8>, CallError> {
    tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let mut salt = [0; SALT];
        getrandom::fill(&mut salt).map_err(|error| anyhow::anyhow!("credential salt: {error}"))?;
        let mut encoded = Vec::with_capacity(1 + SALT + HASH);
        encoded.push(FORMAT);
        encoded.extend_from_slice(&salt);
        encoded.extend_from_slice(&derive(&password, &salt));
        Ok(encoded)
    }).await.map_err(|error| CallError::Internal(error.into()))?.map_err(CallError::Internal)
}

pub(crate) async fn verify(password: String, encoded: Vec<u8>) -> Result<bool, CallError> {
    if !encoded_valid(&encoded) { return Ok(false); }
    tokio::task::spawn_blocking(move || {
        let actual = derive(&password, &encoded[1..1 + SALT]);
        bool::from(actual.as_slice().ct_eq(&encoded[1 + SALT..]))
    }).await.map_err(|error| CallError::Internal(error.into()))
}
