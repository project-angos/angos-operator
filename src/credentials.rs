//! Generated secrets and the Argon2id hashes angos verifies passwords with.

use argon2::password_hash::phc::PasswordHash;
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, json};

/// 32 alphanumeric characters, uniformly drawn: about 190 bits.
pub fn password() -> String {
    use rand::RngExt;
    rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(32)
        .map(char::from)
        .collect()
}

/// A token-service signing key: 32 random bytes, base64.
pub fn signing_key() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    STANDARD.encode(bytes)
}

/// Hashes as `angos argon` does: Argon2id, 19 MiB, 2 iterations, 1 lane.
pub fn hash(password: &str) -> Result<String, String> {
    let params = Params::new(19_456, 2, 1, None).map_err(|e| e.to_string())?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|e| e.to_string())
}

/// Whether `hash` is a hash of `password`, so an unchanged password keeps its
/// hash and the configuration does not churn.
pub fn verifies(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

/// A `.dockerconfigjson` signing in to every host.
pub fn docker_config(hosts: &[String], username: &str, password: &str) -> String {
    let auth = STANDARD.encode(format!("{username}:{password}"));
    let auths: Map<_, _> = hosts
        .iter()
        .map(|host| {
            (
                host.clone(),
                json!({ "username": username, "password": password, "auth": auth }),
            )
        })
        .collect();
    json!({ "auths": auths }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_verifies_its_password_only() {
        let password = password();
        assert_eq!(password.len(), 32);
        let hash = hash(&password).unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{hash}"
        );
        assert!(verifies(&hash, &password));
        assert!(!verifies(&hash, "other"));
        assert!(!verifies("not a hash", &password));
    }

    #[test]
    fn the_signing_key_decodes_to_32_bytes() {
        assert_eq!(STANDARD.decode(signing_key()).unwrap().len(), 32);
    }
}
