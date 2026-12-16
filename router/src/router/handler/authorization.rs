use super::celar_cache::DecisionCache;
use super::{protocol::RequestProtocol, response_string::ResponseString};
use crate::Connection;
use compallm_core::{
    authentication::LlmToken,
    authorization::{
        MemberPermission, MemberPermissionError,
        condition::{CheckPermission, ForAction},
        policy::Action,
    },
    facing_models::FacingModel,
    organization::OrganizationMember,
};
use compallm_postgres::schema::{
    ApiKeySchema, OrganizationMemberSchema, OrganizationSchema, OrganizationStatusSchema,
    UserSchema, UserStatusSchema,
};
use http::{HeaderMap, Method, header::AUTHORIZATION};
use sea_orm::{
    ColumnTrait, DatabaseConnection, DbErr, EntityTrait, ExprTrait, JoinType, ModelTrait,
    QueryFilter, QuerySelect, RelationTrait,
    sea_query::{Condition, Expr},
};
use sec::{Mut, Read, Res};
use std::{io, path::Path, sync::Arc};

pub(in crate::router) type GatewayAuthentication = Result<Option<LlmToken>, DbErr>;

const ANTHROPIC_API_KEY: &str = "x-api-key";
const GEMINI_API_KEY: &str = "x-goog-api-key";

#[derive(Clone)]
pub(in crate::router) struct GatewayAuthorization {
    verification_key: [u8; 32],
    cache: Option<Arc<DecisionCache>>,
}

impl GatewayAuthorization {
    pub(in crate::router) fn new(verification_key: [u8; 32]) -> Self {
        Self {
            verification_key,
            cache: None,
        }
    }

    pub(in crate::router) fn enable_cache(&mut self, directory: &Path) -> io::Result<()> {
        self.cache = Some(Arc::new(DecisionCache::open(
            directory,
            &self.verification_key,
        )?));
        Ok(())
    }

    pub(super) async fn check_model_use(
        &self,
        token: &LlmToken,
        model: FacingModel,
        member: OrganizationMember,
    ) -> Result<(), ResponseString> {
        let allowed = match &self.cache {
            Some(cache) => cache.check(token, model, member).await?,
            None => check_cedar(&model, &member)?,
        };
        if allowed {
            Ok(())
        } else {
            Err(ResponseString::NotFound)
        }
    }
}

pub(in crate::router) async fn authorization(
    connection: Read<'_, Connection>,
    protocol: Read<'_, Option<RequestProtocol>>,
    authority: Res<'_, GatewayAuthorization>,
    database: Res<'_, DatabaseConnection>,
    mut authentication: Mut<'_, GatewayAuthentication>,
) -> io::Result<()> {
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
    let Some(candidate) =
        credential.and_then(|value| LlmToken::decode(value, &authority.verification_key).ok())
    else {
        return Ok(());
    };
    *authentication = find_active_verifier(
        &database,
        i64::try_from(candidate.organization_id()).map_err(io::Error::other)?,
        i64::try_from(candidate.user_id()).map_err(io::Error::other)?,
        i64::try_from(candidate.api_key_id()).map_err(io::Error::other)?,
    )
    .await
    .map(|verifier| {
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

async fn find_active_verifier(
    database: &DatabaseConnection,
    organization_id: i64,
    user_id: i64,
    api_key_id: i64,
) -> Result<Option<Vec<u8>>, DbErr> {
    ApiKeys::find()
        .select_only()
        .column(KeyColumn::Value)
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
        .filter(KeyColumn::OrganizationId.eq(organization_id))
        .filter(KeyColumn::UserId.eq(user_id))
        .filter(KeyColumn::Id.eq(api_key_id))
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
        .filter(OrganizationColumn::Status.eq(OrganizationStatusSchema::Active))
        .into_tuple::<Vec<u8>>()
        .one(database)
        .await
}

pub(super) fn check_cedar(
    model: &FacingModel,
    member: &OrganizationMember,
) -> Result<bool, ResponseString> {
    let permission =
        MemberPermission::try_from(member).map_err(|_| ResponseString::ServiceUnavailable)?;
    match model
        .for_action(Action::FacingModelUse)
        .check_permission(&permission)
    {
        Ok(()) => Ok(true),
        Err(MemberPermissionError::Denied) => Ok(false),
        Err(_) => Err(ResponseString::NotFound),
    }
}
