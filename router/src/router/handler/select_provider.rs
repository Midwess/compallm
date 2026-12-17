use super::protocol::Protocol;
use super::{
    authorization::GatewayAuthentication, decode_request::RequestDecode,
    response_string::ResponseString,
};
use codec::{
    encoder::{Encoder, EncoderStatus},
    json::JsonEncoder,
    llm::text::{
        component::TextRequestComponent,
        protocol::{
            anthropic::request::{AnthropicRequestEncoder, AnthropicRequestEncoderConfiguration},
            copenai::request::RequestEncodeError,
            copenai::request::{
                CompatibleOpenAIRequestEncoder, CompatibleOpenAIRequestEncoderConfiguration,
            },
            gemini::request::{GeminiRequestEncoder, GeminiRequestEncoderConfiguration},
            ollama::request::{OllamaRequestEncoder, OllamaRequestEncoderConfiguration},
            openai_response::request::{
                OpenAIResponseRequestEncoder, OpenAIResponseRequestEncoderConfiguration,
            },
        },
    },
};
use compallm_core::{
    authentication::LlmToken,
    catalog::configuration::{Connection, Headers, Protocol as CatalogProtocol},
    integrated::ProviderApiKey,
};
use compallm_postgres::{
    catalog::{
        CatalogModelSchema, CatalogProviderSchema,
        assembly::{decode_connection, decode_model_connections},
    },
    schema::{
        FacingModelSchema, IntegratedModelSchema, IntegratedProviderSchema,
        OrganizationMemberSchema, OrganizationSchema, OrganizationStatusSchema, RouterRouteSchema,
        RouterSchema, UserSchema, UserStatusSchema,
    },
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityName, EntityTrait,
    ExprTrait, FromQueryResult, JoinType, ModelTrait, QueryFilter, QueryOrder, QuerySelect,
    QueryTrait, RelationTrait,
    sea_query::{Alias, Expr, Query, SelectStatement},
};
use sec::{Mut, Read, Res};
use serde_json::Value;
use std::io;

pub(in crate::router) struct SelectedProvider {
    pub(super) target: ProviderTarget,
    pub(super) encoder: Option<RequestEncoder<'static>>,
}

pub(in crate::router) async fn select_provider(
    request: Read<'_, RequestDecode>,
    authentication: Read<'_, GatewayAuthentication>,
    database: Res<'_, DatabaseConnection>,
    mut selected: Mut<'_, Result<SelectedProvider, ResponseString>>,
) -> io::Result<()> {
    let RequestDecode::Decoded {
        model: Some(model), ..
    } = &*request
    else {
        return Err(io::Error::other("request model missing"));
    };
    let Ok(Some(token)) = &*authentication else {
        return Err(io::Error::other("request authority missing"));
    };
    *selected = match resolve_provider(&database, token, model).await {
        Ok(target) => SelectedProvider::try_from(target),
        Err(rejection) => Err(rejection),
    };
    Ok(())
}

impl TryFrom<ProviderTarget> for SelectedProvider {
    type Error = ResponseString;

    fn try_from(target: ProviderTarget) -> Result<Self, Self::Error> {
        let encoder_protocol = match target.protocol {
            CatalogProtocol::Openai | CatalogProtocol::Openrouter | CatalogProtocol::Xai => {
                Protocol::ChatCompletions
            }
            CatalogProtocol::OpenaiResponses => Protocol::Responses,
            CatalogProtocol::Anthropic => Protocol::Messages,
            CatalogProtocol::Gemini => Protocol::Gemini(&target.model),
            CatalogProtocol::Minimax => return Err(ResponseString::NotImplemented),
        };
        let encoder = select_encoder(encoder_protocol, None);
        Ok(Self {
            target,
            encoder: Some(encoder),
        })
    }
}

pub enum RequestEncoder<'model> {
    ChatCompletions(CompatibleOpenAIRequestEncoder<'model>),
    Responses(OpenAIResponseRequestEncoder<'model>),
    Messages(AnthropicRequestEncoder<'model>),
    Gemini(GeminiRequestEncoder<'model>),
    OllamaChat(OllamaRequestEncoder<'model>),
}

/// Selects the request encoder for the upstream protocol and model.
pub fn select_encoder<'model>(
    protocol: Protocol<'_>,
    model: Option<&'model str>,
) -> RequestEncoder<'model> {
    let json = JsonEncoder::new();
    match protocol {
        Protocol::ChatCompletions => {
            RequestEncoder::ChatCompletions(CompatibleOpenAIRequestEncoder::new(
                json,
                CompatibleOpenAIRequestEncoderConfiguration {
                    model,
                    ..Default::default()
                },
            ))
        }
        Protocol::Responses => RequestEncoder::Responses(OpenAIResponseRequestEncoder::new(
            json,
            OpenAIResponseRequestEncoderConfiguration {
                model,
                ..Default::default()
            },
        )),
        Protocol::Messages => RequestEncoder::Messages(AnthropicRequestEncoder::new(
            json,
            AnthropicRequestEncoderConfiguration {
                model,
                ..Default::default()
            },
        )),
        Protocol::Gemini(_) => RequestEncoder::Gemini(GeminiRequestEncoder::new(
            json,
            GeminiRequestEncoderConfiguration {
                model,
                ..Default::default()
            },
        )),
        Protocol::OllamaChat => RequestEncoder::OllamaChat(OllamaRequestEncoder::new(
            json,
            OllamaRequestEncoderConfiguration { model },
        )),
    }
}

impl<'a> Encoder<TextRequestComponent<&'a str>> for RequestEncoder<'_> {
    type Error = RequestEncodeError;

    fn next(
        &mut self,
        component: Option<&mut TextRequestComponent<&'a str>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        match self {
            Self::ChatCompletions(encoder) => encoder.next(component, output),
            Self::Responses(encoder) => encoder.next(component, output),
            Self::Messages(encoder) => encoder.next(component, output),
            Self::Gemini(encoder) => encoder.next(component, output),
            Self::OllamaChat(encoder) => encoder.next(component, output),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        match self {
            Self::ChatCompletions(encoder) => {
                Encoder::<TextRequestComponent<&str>>::finish(encoder)
            }
            Self::Responses(encoder) => Encoder::<TextRequestComponent<&str>>::finish(encoder),
            Self::Messages(encoder) => Encoder::<TextRequestComponent<&str>>::finish(encoder),
            Self::Gemini(encoder) => Encoder::<TextRequestComponent<&str>>::finish(encoder),
            Self::OllamaChat(encoder) => Encoder::<TextRequestComponent<&str>>::finish(encoder),
        }
    }
}

type FacingModels = <FacingModelSchema as ModelTrait>::Entity;
type FacingColumn = <FacingModels as EntityTrait>::Column;
type Routers = <RouterSchema as ModelTrait>::Entity;
type RouterColumn = <Routers as EntityTrait>::Column;
type Routes = <RouterRouteSchema as ModelTrait>::Entity;
type RouteColumn = <Routes as EntityTrait>::Column;
type IntegratedModels = <IntegratedModelSchema as ModelTrait>::Entity;
type IntegratedModelColumn = <IntegratedModels as EntityTrait>::Column;
type IntegratedProviders = <IntegratedProviderSchema as ModelTrait>::Entity;
type IntegratedProviderColumn = <IntegratedProviders as EntityTrait>::Column;
type CatalogModels = <CatalogModelSchema as ModelTrait>::Entity;
type CatalogModelColumn = <CatalogModels as EntityTrait>::Column;
type CatalogProviders = <CatalogProviderSchema as ModelTrait>::Entity;
type CatalogProviderColumn = <CatalogProviders as EntityTrait>::Column;

type Members = <OrganizationMemberSchema as ModelTrait>::Entity;
type MemberColumn = <Members as EntityTrait>::Column;
type Organizations = <OrganizationSchema as ModelTrait>::Entity;
type OrganizationColumn = <Organizations as EntityTrait>::Column;
type Users = <UserSchema as ModelTrait>::Entity;
type UserColumn = <Users as EntityTrait>::Column;

pub(super) struct ProviderTarget {
    pub(super) model: String,
    pub(super) protocol: CatalogProtocol,
    pub(super) connection: Connection,
    pub(super) provider_connection: Connection,
    pub(super) model_headers: Headers,
    pub(super) provider_headers: Headers,
    pub(super) credential: Option<ProviderApiKey>,
}

#[derive(FromQueryResult)]
struct UpstreamRow {
    upstream_model: String,
    model_connections: Value,
    model_headers: Value,
    provider_connection: Value,
    provider_headers: Value,
    credentials: Option<String>,
}

async fn resolve_provider(
    db: &DatabaseConnection,
    token: &LlmToken,
    name: &str,
) -> Result<ProviderTarget, ResponseString> {
    let unavailable = ResponseString::ServiceUnavailable;
    let organization = i64::try_from(token.organization_id()).map_err(|_| unavailable)?;
    let user = i64::try_from(token.user_id()).map_err(|_| unavailable)?;
    let query = routing_query(organization, user, name);
    let rows = db.query_all(&query).await.map_err(|_| unavailable)?;
    let [row] = rows.as_slice() else {
        return Err(ResponseString::NotFound);
    };
    if !row
        .try_get::<bool>("", "model_enabled")
        .map_err(|_| unavailable)?
    {
        return Err(ResponseString::NotFound);
    }
    ProviderTarget::try_from(UpstreamRow::from_query_result(row, "").map_err(|_| unavailable)?)
}

fn matching_models(organization: i64, name: &str) -> SelectStatement {
    let newer = Alias::new("newer");
    let current = Alias::new("facing_models");
    let newer_revision = Query::select()
        .expr(Expr::val(1))
        .from_as(FacingModels::default().table_ref(), newer.clone())
        .and_where(Expr::col((newer.clone(), FacingColumn::OrganizationId)).eq(organization))
        .and_where(
            Expr::col((newer.clone(), FacingColumn::ResourceId))
                .eq(Expr::col((current.clone(), FacingColumn::ResourceId))),
        )
        .and_where(
            Expr::col((newer, FacingColumn::Revision))
                .gt(Expr::col((current, FacingColumn::Revision))),
        )
        .to_owned();
    FacingModels::find()
        .filter(FacingColumn::OrganizationId.eq(organization))
        .filter(Expr::exists(newer_revision).not())
        .filter(
            Condition::any()
                .add(FacingColumn::ResourceKey.eq(name))
                .add(FacingColumn::Name.eq(name)),
        )
        .limit(2)
        .into_query()
}

fn routing_query(organization: i64, user: i64, name: &str) -> SelectStatement {
    let model = "matched_model";
    let member = "active_member";
    let route = "first_route";
    let mut query = Query::select();
    query
        .from_subquery(matching_models(organization, name), model)
        .join_subquery(
            JoinType::InnerJoin,
            active_member(organization, user),
            member,
            Expr::val(true),
        )
        .join_lateral(
            JoinType::LeftJoin,
            first_route(model),
            route,
            Expr::val(true),
        )
        .join(
            JoinType::LeftJoin,
            IntegratedModels::default().table_ref(),
            IntegratedModelColumn::Id
                .into_expr()
                .eq(Expr::col((route, RouteColumn::IntegratedModelId)))
                .and(IntegratedModelColumn::Enabled.eq(true)),
        )
        .join(
            JoinType::LeftJoin,
            IntegratedProviders::default().table_ref(),
            IntegratedProviderColumn::Id
                .into_expr()
                .eq(IntegratedModelColumn::IntegratedProviderId.into_expr())
                .and(IntegratedProviderColumn::OrganizationId.eq(organization)),
        )
        .join(
            JoinType::LeftJoin,
            CatalogModels::default().table_ref(),
            CatalogModelColumn::Id
                .into_expr()
                .eq(IntegratedModelColumn::ModelCatalogId.into_expr()),
        )
        .join(
            JoinType::LeftJoin,
            CatalogProviders::default().table_ref(),
            CatalogProviderColumn::Id
                .into_expr()
                .eq(IntegratedProviderColumn::ProviderCatalogId.into_expr()),
        )
        .expr_as(
            CatalogModelColumn::UpstreamModelId.into_expr(),
            "upstream_model",
        )
        .expr_as(
            CatalogModelColumn::Connections.into_expr(),
            "model_connections",
        )
        .expr_as(CatalogModelColumn::Headers.into_expr(), "model_headers")
        .expr_as(
            CatalogProviderColumn::Connection.into_expr(),
            "provider_connection",
        )
        .expr_as(
            CatalogProviderColumn::Headers.into_expr(),
            "provider_headers",
        )
        .expr_as(
            IntegratedProviderColumn::Credentials.into_expr(),
            "credentials",
        );
    query.expr_as(Expr::col((model, FacingColumn::Enabled)), "model_enabled");
    query
}

fn first_route(model: &'static str) -> SelectStatement {
    let mut route = Routes::find()
        .select_only()
        .column(RouteColumn::IntegratedModelId)
        .filter(
            RouterColumn::Id
                .into_expr()
                .eq(Expr::col((model, FacingColumn::RouterId))),
        )
        .filter(
            RouterColumn::OrganizationId
                .into_expr()
                .eq(Expr::col((model, FacingColumn::OrganizationId))),
        )
        .filter(
            RouterColumn::FacingModelRevisionId
                .into_expr()
                .eq(Expr::col((model, FacingColumn::Id))),
        )
        .order_by_asc(RouteColumn::Priority)
        .order_by_asc(RouteColumn::Id)
        .limit(1)
        .into_query();
    route.join(
        JoinType::InnerJoin,
        Routers::default().table_ref(),
        RouterColumn::Id
            .into_expr()
            .eq(RouteColumn::RouterId.into_expr()),
    );
    route
}

fn active_member(organization: i64, user: i64) -> SelectStatement {
    Members::find_by_id((organization, user))
        .select_only()
        .column(MemberColumn::UserId)
        .join(
            JoinType::InnerJoin,
            <Members as EntityTrait>::Relation::Organizations.def(),
        )
        .join(
            JoinType::InnerJoin,
            <Members as EntityTrait>::Relation::Users.def(),
        )
        .filter(MemberColumn::Status.eq(UserStatusSchema::Active))
        .filter(OrganizationColumn::Status.eq(OrganizationStatusSchema::Active))
        .filter(UserColumn::Status.eq(UserStatusSchema::Active))
        .into_query()
}

impl TryFrom<UpstreamRow> for ProviderTarget {
    type Error = ResponseString;

    fn try_from(row: UpstreamRow) -> Result<Self, Self::Error> {
        let UpstreamRow {
            upstream_model,
            model_connections,
            model_headers,
            provider_connection,
            provider_headers,
            credentials,
        } = row;
        let unavailable = ResponseString::ServiceUnavailable;
        let connections = decode_model_connections(model_connections).map_err(|_| unavailable)?;
        if connections.len() != 1 {
            return Err(unavailable);
        }
        let (protocol, mut connection) = connections.into_iter().next().ok_or(unavailable)?;
        let provider_connection =
            decode_connection(provider_connection).map_err(|_| unavailable)?;
        connection
            .base_url
            .clone_from(&provider_connection.base_url);
        let credential = credentials
            .map(ProviderApiKey::try_from)
            .transpose()
            .map_err(|_| unavailable)?;
        Ok(Self {
            model: upstream_model,
            protocol,
            connection,
            provider_connection,
            model_headers: serde_json::from_value(model_headers).map_err(|_| unavailable)?,
            provider_headers: serde_json::from_value(provider_headers).map_err(|_| unavailable)?,
            credential,
        })
    }
}
