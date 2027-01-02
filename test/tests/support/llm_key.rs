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

/// The stored row of the key in the token.
pub fn verifier_row(token: &LlmToken, verifier: [u8; 32]) -> BTreeMap<&'static str, Value> {
    let id = |id: u64| Value::from(i64::try_from(id).unwrap());
    BTreeMap::from([
        ("organization_id", id(token.organization_id())),
        ("user_id", id(token.user_id())),
        ("id", id(token.api_key_id())),
        ("value", verifier.to_vec().into()),
    ])
}

pub fn database_with_missing_models(
    matches: impl IntoIterator<Item = Option<bool>>,
    valid_bodies: usize,
) -> DatabaseConnection {
    let token = LlmToken::decode(&token(), &verification_key()).unwrap();
    let mut valid_bodies = valid_bodies;
    MockDatabase::new(DbBackend::Postgres)
        .append_query_results(matches.into_iter().flat_map(|matches| {
            let include_model = matches == Some(true) && valid_bodies > 0;
            if include_model {
                valid_bodies -= 1;
            }
            let verifier = matches.map(|matches| {
                let verifier = if matches { *token.digest() } else { [0; 32] };
                verifier_row(&token, verifier)
            });
            let missing_model = include_model.then_some([None, None]);
            std::iter::once(verifier).chain(missing_model.into_iter().flatten())
        }))
        .into_connection()
}
