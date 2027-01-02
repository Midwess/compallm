use super::protocol::RequestProtocol;
use crate::{
    Connection,
    router::{
        RouterError,
        batch_read::{BatchReader, unnest},
    },
};
use compallm_core::authentication::LlmToken;
use compallm_postgres::schema::{
    ApiKeySchema, OrganizationMemberSchema, OrganizationSchema, OrganizationStatusSchema,
    UserSchema, UserStatusSchema,
};
use http::{HeaderMap, Method, header::AUTHORIZATION};
use sea_orm::{
    ColumnTrait, DatabaseConnection, DbErr, EntityTrait, ExprTrait, FromQueryResult, JoinType,
    ModelTrait, QueryFilter, QuerySelect, QueryTrait, RelationTrait,
    sea_query::{Condition, Expr, IntoIden},
};
use sec::{Mut, Read, Res};
use std::collections::HashMap;

pub(in crate::router) struct LlmVerificationKey(pub(in crate::router) [u8; 32]);
pub(in crate::router) type GatewayAuthentication = Result<Option<LlmToken>, RouterError>;

const ANTHROPIC_API_KEY: &str = "x-api-key";
const GEMINI_API_KEY: &str = "x-goog-api-key";

pub(in crate::router) async fn authorization(
    connection: Read<'_, Connection>,
    protocol: Read<'_, Option<RequestProtocol>>,
    key: Res<'_, LlmVerificationKey>,
    api_keys: Res<'_, ApiKeyReader>,
    mut authentication: Mut<'_, GatewayAuthentication>,
) -> Result<(), RouterError> {
    *authentication = Ok(None);
    let headers = connection.headers();
    if connection.method() != Method::POST || has_competing_credentials(headers) {
        return Ok(());
    }
    let credential = match *protocol {
        Some(RequestProtocol::ChatCompletions) => {
            authorize_openai_compatible_chat_completions(headers)
        }
        Some(RequestProtocol::Responses) => authorize_openai_responses(headers),
        Some(RequestProtocol::Messages) => authorize_anthropic_messages(headers),
        Some(RequestProtocol::Gemini { .. }) => authorize_google_gemini(headers),
        Some(RequestProtocol::OllamaChat) => authorize_ollama_chat(headers),
        None => None,
    };
    let Some(candidate) = credential.and_then(|value| LlmToken::decode(value, &key.0).ok()) else {
        return Ok(());
    };
    let id = ApiKeyId {
        organization_id: i64::try_from(candidate.organization_id())
            .map_err(RouterError::InvalidKeyIdentity)?,
        user_id: i64::try_from(candidate.user_id()).map_err(RouterError::InvalidKeyIdentity)?,
        api_key_id: i64::try_from(candidate.api_key_id())
            .map_err(RouterError::InvalidKeyIdentity)?,
    };
    *authentication = api_keys.read(id).await.map(|verifier| {
        verifier
            .filter(|value| candidate.matches_digest(value))
            .map(|_| candidate)
    });
    Ok(())
}

fn authorize_openai_compatible_chat_completions(headers: &HeaderMap) -> Option<&str> {
    bearer_credential(headers)
}

fn authorize_openai_responses(headers: &HeaderMap) -> Option<&str> {
    bearer_credential(headers)
}

fn authorize_anthropic_messages(headers: &HeaderMap) -> Option<&str> {
    api_key_credential(headers, ANTHROPIC_API_KEY).or_else(|| bearer_credential(headers))
}

fn authorize_google_gemini(headers: &HeaderMap) -> Option<&str> {
    api_key_credential(headers, GEMINI_API_KEY).or_else(|| bearer_credential(headers))
}

fn authorize_ollama_chat(headers: &HeaderMap) -> Option<&str> {
    bearer_credential(headers)
}

fn has_competing_credentials(headers: &HeaderMap) -> bool {
    [AUTHORIZATION.as_str(), ANTHROPIC_API_KEY, GEMINI_API_KEY]
        .into_iter()
        .flat_map(|name| headers.get_all(name))
        .nth(1)
        .is_some()
}

fn api_key_credential<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn bearer_credential(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let mut parts = value.split_ascii_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(scheme), Some(token), None) if scheme.eq_ignore_ascii_case("Bearer") => Some(token),
        _ => None,
    }
}

type ApiKeys = <ApiKeySchema as ModelTrait>::Entity;
type KeyColumn = <ApiKeys as EntityTrait>::Column;
type Members = <OrganizationMemberSchema as ModelTrait>::Entity;
type MemberColumn = <Members as EntityTrait>::Column;
type Organizations = <OrganizationSchema as ModelTrait>::Entity;
type OrganizationColumn = <Organizations as EntityTrait>::Column;
type Users = <UserSchema as ModelTrait>::Entity;
type UserColumn = <Users as EntityTrait>::Column;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in crate::router) struct ApiKeyId {
    organization_id: i64,
    user_id: i64,
    api_key_id: i64,
}

#[derive(FromQueryResult)]
struct ApiKeyRow {
    organization_id: i64,
    user_id: i64,
    id: i64,
    value: Vec<u8>,
}

pub(in crate::router) type ApiKeyReader = BatchReader<ApiKeyId, Vec<u8>>;

/// Reads the stored verifiers of the keys that are usable now.
pub(in crate::router) async fn read_api_keys(
    database: DatabaseConnection,
    ids: Vec<ApiKeyId>,
) -> Result<HashMap<ApiKeyId, Vec<u8>>, DbErr> {
    let requested = "requested_keys".into_iden();
    let column = |name: &'static str| Expr::col((requested.clone(), name));
    let values = |value: fn(&ApiKeyId) -> i64| ids.iter().map(value).collect::<Vec<_>>().into();
    let mut query = ApiKeys::find()
        .select_only()
        .columns([
            KeyColumn::OrganizationId,
            KeyColumn::UserId,
            KeyColumn::Id,
            KeyColumn::Value,
        ])
        .join(
            JoinType::InnerJoin,
            <ApiKeys as EntityTrait>::Relation::OrganizationMembers.def(),
        )
        .join(
            JoinType::InnerJoin,
            <Members as EntityTrait>::Relation::Organizations.def(),
        )
        .join(
            JoinType::InnerJoin,
            <Members as EntityTrait>::Relation::Users.def(),
        )
        .filter(KeyColumn::RevokedAt.is_null())
        .filter(
            Condition::any().add(KeyColumn::ExpiresAt.is_null()).add(
                KeyColumn::ExpiresAt
                    .into_expr()
                    .gt(Expr::current_timestamp()),
            ),
        )
        .filter(MemberColumn::Status.eq(UserStatusSchema::Active))
        .filter(UserColumn::Status.eq(UserStatusSchema::Active))
        .filter(OrganizationColumn::Status.eq(OrganizationStatusSchema::Active));
    QueryTrait::query(&mut query).join_subquery(
        JoinType::InnerJoin,
        unnest([
            ("organization_id", values(|id| id.organization_id)),
            ("user_id", values(|id| id.user_id)),
            ("id", values(|id| id.api_key_id)),
        ]),
        requested.clone(),
        KeyColumn::OrganizationId
            .into_expr()
            .eq(column("organization_id"))
            .and(KeyColumn::UserId.into_expr().eq(column("user_id")))
            .and(KeyColumn::Id.into_expr().eq(column("id"))),
    );
    let rows = query.into_model::<ApiKeyRow>().all(&database).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let id = ApiKeyId {
                organization_id: row.organization_id,
                user_id: row.user_id,
                api_key_id: row.id,
            };
            (id, row.value)
        })
        .collect())
}
