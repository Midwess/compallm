use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use compallm_core::authentication::LlmToken;
use sea_orm::{DatabaseConnection, DbBackend, MockDatabase, Value};
use std::collections::BTreeMap;

pub fn verification_key() -> [u8; 32] {
    LlmToken::verification_key(b"test-signing-secret-at-least-32-bytes").unwrap()
}

pub fn token() -> String {
    encode(
        r#"{"org_id":"7000000000000000000","user_id":"7000000000000000101","api_key_id":"7000000000000090001","secret":"1"}"#,
    )
}

pub fn encode(payload: &str) -> String {
    format!("{}{}", LlmToken::PREFIX, URL_SAFE_NO_PAD.encode(payload))
}

pub fn database(matches: impl IntoIterator<Item = Option<bool>>) -> DatabaseConnection {
    let token = LlmToken::decode(&token(), &verification_key()).unwrap();
    MockDatabase::new(DbBackend::Postgres)
        .append_query_results(matches.into_iter().map(|matches| {
            matches.map(|matches| {
                let verifier = if matches { *token.digest() } else { [0; 32] };
                BTreeMap::from([("value", Value::from(verifier.to_vec()))])
            })
        }))
        .into_connection()
}
