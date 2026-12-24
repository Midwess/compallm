use super::protocol::Protocol;
use super::{authorization::GatewayAuthentication, decode_request::RequestDecode};
use crate::router::RouterError;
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
use compallm_postgres::repository::route_health::RouteHealth;
use compallm_postgres::{
    catalog::{
        CatalogModelSchema, CatalogProviderSchema,
        assembly::{decode_connection, decode_model_connections},
    },
    schema::{
        FacingModelSchema, IntegratedModelSchema, IntegratedProviderSchema, RouterRouteSchema,
    },
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityName, EntityTrait, ExprTrait,
    FromQueryResult, JoinType, ModelTrait,
    sea_query::{Expr, Order, Query, SelectStatement},
};
use sec::{Mut, Read, Res};
use serde_json::Value;

pub(in crate::router) struct SelectedProvider {
    pub(super) target: ProviderTarget,
}

pub(in crate::router) async fn select_provider(
    request: Read<'_, RequestDecode>,
    authentication: Read<'_, GatewayAuthentication>,
    database: Res<'_, DatabaseConnection>,
    mut selected: Mut<'_, Result<SelectedProvider, RouterError>>,
) -> Result<(), RouterError> {
    let RequestDecode::Decoded {
        model: Some(model), ..
    } = &*request
    else {
        return Err(RouterError::State("request model missing"));
    };
    let Ok(Some(token)) = &*authentication else {
        return Err(RouterError::State("request authority missing"));
    };
    *selected = resolve_provider(&database, token, model)
        .await
        .map(|target| SelectedProvider { target });
    Ok(())
}

impl SelectedProvider {
    pub(in crate::router) fn health(&self) -> RouteHealth {
        self.target.health
    }

    pub(super) fn request_encoder(&self) -> Result<RequestEncoder<'static>, RouterError> {
        let encoder_protocol = match self.target.protocol {
            CatalogProtocol::Openai | CatalogProtocol::Openrouter | CatalogProtocol::Xai => {
                Protocol::ChatCompletions
            }
            CatalogProtocol::OpenaiResponses => Protocol::Responses,
            CatalogProtocol::Anthropic => Protocol::Messages,
            CatalogProtocol::Gemini => Protocol::Gemini(&self.target.model),
            CatalogProtocol::Minimax => {
                return Err(RouterError::Unsupported("upstream request protocol"));
            }
        };
        Ok(select_encoder(encoder_protocol, None))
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

pub(super) struct ProviderTarget {
    pub(super) model: String,
    pub(super) protocol: CatalogProtocol,
    pub(super) connection: Connection,
    pub(super) provider_connection: Connection,
    pub(super) model_headers: Headers,
    pub(super) provider_headers: Headers,
    pub(super) credential: Option<ProviderApiKey>,
    pub(super) health: RouteHealth,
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
) -> Result<ProviderTarget, RouterError> {
    let unavailable = || RouterError::ProviderConfiguration("invalid route configuration");
    let organization = i64::try_from(token.organization_id()).map_err(|_| unavailable())?;
    let query = routing_query(organization, name);
    let rows = db.query_all(&query).await.map_err(RouterError::Database)?;
    if rows.is_empty() {
        return Err(RouterError::RouteNotFound);
    }
    for row in &rows {
        let healthy: bool = row.try_get("", "healthy").map_err(RouterError::Database)?;
        let probe_ready: Option<bool> = row
            .try_get("", "probe_ready")
            .map_err(RouterError::Database)?;
        if !healthy && probe_ready != Some(true) {
            continue;
        }
        let health = RouteHealth::new(
            row.try_get("", "route_id").map_err(RouterError::Database)?,
            row.try_get("", "router_id")
                .map_err(RouterError::Database)?,
        );
        let data = UpstreamRow::from_query_result(row, "").map_err(RouterError::Database)?;
        let mut target = ProviderTarget::try_from((data, health))?;
        if !healthy {
            let Some(claim) = health.claim(db).await.map_err(RouterError::Database)? else {
                continue;
            };
            target.health = claim;
        }
        return Ok(target);
    }
    Err(RouterError::RoutesCoolingDown)
}

fn routing_query(organization: i64, name: &str) -> SelectStatement {
    let mut query = Query::select();
    query
        .from(FacingModels::default().table_ref())
        .join(
            JoinType::InnerJoin,
            Routes::default().table_ref(),
            RouteColumn::RouterId
                .into_expr()
                .eq(FacingColumn::RouterId.into_expr()),
        )
        .join(
            JoinType::InnerJoin,
            IntegratedModels::default().table_ref(),
            IntegratedModelColumn::Id
                .into_expr()
                .eq(RouteColumn::IntegratedModelId.into_expr())
                .and(IntegratedModelColumn::Enabled.eq(true)),
        )
        .join(
            JoinType::InnerJoin,
            IntegratedProviders::default().table_ref(),
            IntegratedProviderColumn::Id
                .into_expr()
                .eq(IntegratedModelColumn::IntegratedProviderId.into_expr())
                .and(IntegratedProviderColumn::OrganizationId.eq(organization)),
        )
        .join(
            JoinType::InnerJoin,
            CatalogModels::default().table_ref(),
            CatalogModelColumn::Id
                .into_expr()
                .eq(IntegratedModelColumn::ModelCatalogId.into_expr()),
        )
        .join(
            JoinType::InnerJoin,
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
    query
        .and_where(FacingColumn::OrganizationId.eq(organization))
        .and_where(FacingColumn::Name.eq(name))
        .and_where(FacingColumn::Enabled.eq(true))
        .expr_as(RouteColumn::Id.into_expr(), "route_id")
        .expr_as(RouteColumn::RouterId.into_expr(), "router_id")
        .expr_as(RouteColumn::Unavailable.is_null(), "healthy")
        .expr_as(
            RouteColumn::Unavailable
                .into_expr()
                .lte(Expr::current_timestamp())
                .and(
                    RouteColumn::ProbeUntil.is_null().or(RouteColumn::ProbeUntil
                        .into_expr()
                        .lte(Expr::current_timestamp())),
                ),
            "probe_ready",
        )
        .order_by_expr(RouteColumn::Priority.into_expr(), Order::Asc);
    query
}

impl TryFrom<(UpstreamRow, RouteHealth)> for ProviderTarget {
    type Error = RouterError;

    fn try_from((row, health): (UpstreamRow, RouteHealth)) -> Result<Self, Self::Error> {
        let UpstreamRow {
            upstream_model,
            model_connections,
            model_headers,
            provider_connection,
            provider_headers,
            credentials,
        } = row;
        let unavailable = || RouterError::ProviderConfiguration("invalid route configuration");
        let connections = decode_model_connections(model_connections).map_err(|_| unavailable())?;
        if connections.len() != 1 {
            return Err(unavailable());
        }
        let (protocol, mut connection) = connections.into_iter().next().ok_or_else(unavailable)?;
        let provider_connection =
            decode_connection(provider_connection).map_err(|_| unavailable())?;
        connection
            .base_url
            .clone_from(&provider_connection.base_url);
        let credential = credentials
            .map(ProviderApiKey::try_from)
            .transpose()
            .map_err(|_| unavailable())?;
        Ok(Self {
            model: upstream_model,
            protocol,
            connection,
            provider_connection,
            model_headers: serde_json::from_value(model_headers).map_err(|_| unavailable())?,
            provider_headers: serde_json::from_value(provider_headers)
                .map_err(|_| unavailable())?,
            credential,
            health,
        })
    }
}
