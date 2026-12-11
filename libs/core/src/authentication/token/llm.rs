use crate::authentication::AuthError;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::borrow::Cow;
use subtle::ConstantTimeEq;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireKey<'a> {
    #[serde(borrow)]
    org_id: Cow<'a, str>,
    #[serde(borrow)]
    user_id: Cow<'a, str>,
    #[serde(borrow)]
    api_key_id: Cow<'a, str>,
    #[serde(borrow)]
    secret: Cow<'a, str>,
}

/// Unverified gateway key IDs and the digest of its secret.
pub struct LlmToken {
    organization_id: u64,
    user_id: u64,
    api_key_id: u64,
    digest: [u8; 32],
}

impl LlmToken {
    pub const PREFIX: &str = "sk-compallm-v1.";
    const MAX_ENCODED_BYTES: usize = 512;

    pub fn verification_key(auth_secret: &[u8]) -> Result<[u8; 32], AuthError> {
        if auth_secret.len() < 32 {
            return Err(AuthError::InvalidConfiguration);
        }
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(None, auth_secret)
            .expand(b"compallm/llm-api-key/v1", &mut key)
            .map_err(|_| AuthError::InvalidConfiguration)?;
        Ok(key)
    }

    pub fn decode(encoded: &str, verification_key: &[u8; 32]) -> Result<Self, AuthError> {
        let payload = encoded
            .strip_prefix(Self::PREFIX)
            .filter(|payload| payload.len() <= Self::MAX_ENCODED_BYTES)
            .ok_or(AuthError::InvalidToken)?;
        let mut bytes = [0; Self::MAX_ENCODED_BYTES / 4 * 3];
        let len = URL_SAFE_NO_PAD
            .decode_slice(payload, &mut bytes)
            .map_err(|_| AuthError::InvalidToken)?;
        let key: WireKey<'_> =
            serde_json::from_slice(&bytes[..len]).map_err(|_| AuthError::InvalidToken)?;
        let parse_id = |id: &str| {
            if !id.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(AuthError::InvalidToken);
            }
            id.parse::<u64>().map_err(|_| AuthError::InvalidToken)
        };
        Self::from_secret(
            parse_id(&key.org_id)?,
            parse_id(&key.user_id)?,
            parse_id(&key.api_key_id)?,
            &key.secret,
            verification_key,
        )
    }

    pub fn from_secret(
        organization_id: u64,
        user_id: u64,
        api_key_id: u64,
        secret: &str,
        verification_key: &[u8; 32],
    ) -> Result<Self, AuthError> {
        if secret.is_empty()
            || !secret
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || [organization_id, user_id, api_key_id]
                .iter()
                .any(|&id| id == 0 || id > i64::MAX as u64)
        {
            return Err(AuthError::InvalidToken);
        }

        let mut mac = Hmac::<Sha256>::new_from_slice(verification_key)
            .map_err(|_| AuthError::InvalidConfiguration)?;
        mac.update(secret.as_bytes());
        Ok(Self {
            organization_id,
            user_id,
            api_key_id,
            digest: mac.finalize().into_bytes().into(),
        })
    }

    pub fn organization_id(&self) -> u64 {
        self.organization_id
    }

    pub fn user_id(&self) -> u64 {
        self.user_id
    }

    pub fn api_key_id(&self) -> u64 {
        self.api_key_id
    }

    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub fn matches_digest(&self, stored_digest: &[u8]) -> bool {
        bool::from(self.digest.as_slice().ct_eq(stored_digest))
    }
}
