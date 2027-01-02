use super::protocol::Protocol;
use super::{authorization::GatewayAuthentication, decode_request::RequestDecode};
use crate::router::{
    RouterError,
    batch_read::{BatchReader, unnest},
    route_health::{
        CooldownDuration, Probe, ROUTE_TABLE, RouteColumn, Routes, statement_timestamp,
    },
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
        usage_pricing::{PriceBooks, RoutePrices, with_prices},
    },
    schema::{FacingModelSchema, IntegratedModelSchema, IntegratedProviderSchema},
};
use object_lock::LeaseQueryExt;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityName, EntityTrait, ExprTrait,
    FromQueryResult, JoinType, ModelTrait,
    sea_query::{Asterisk, Condition, Expr, IntoIden, Order, Query, SelectStatement},
};
use sec::{Mut, Read, Res};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

pub(in crate::router) struct SelectedProvider {
    pub(super) target: Arc<ProviderTarget>,
    pub(in crate::router) route_id: i64,
    pub(in crate::router) probe: Option<Probe>,
    pub(in crate::router) usage: UsageRoute,
}

#[derive(Clone)]
pub(in crate::router) struct UsageRoute {
    pub(super) facing_model_revision_id: i64,
    pub(super) facing_model_id: i64,
    pub(super) provider_model_id: i64,
    pub(super) provider_id: i64,
    pub(super) price_book_id: Option<i64>,
    pub(super) prices: RoutePrices,
}

#[derive(Default)]
pub(in crate::router) struct ExcludedRoutes(pub(in crate::router) Vec<i64>);

pub(in crate::router) async fn select_provider(
    request: Read<'_, RequestDecode>,
    authentication: Read<'_, GatewayAuthentication>,
    database: Res<'_, DatabaseConnection>,
    routes: Res<'_, RouteReader>,
    cooldown: Res<'_, CooldownDuration>,
    mut selected: Mut<'_, Result<SelectedProvider, RouterError>>,
    mut excluded: Mut<'_, ExcludedRoutes>,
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
    *selected = resolve_provider(
        &database,
        &routes,
        token,
        model,
        &mut excluded.0,
        cooldown.0,
    )
    .await;
    Ok(())
}

impl SelectedProvider {
    pub(super) fn request_encoder(&self) -> Result<RequestEncoder<'_>, RouterError> {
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
        Ok(select_encoder(encoder_protocol, Some(&self.target.model)))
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
}

#[derive(FromQueryResult)]
struct UpstreamRow {
    organization_id: i64,
    model_name: String,
    route_id: i64,
    facing_model_revision_id: i64,
    facing_model_id: i64,
    provider_model_id: i64,
    provider_id: i64,
    price_book_id: Option<i64>,
    provider_price_book_id: Option<i64>,
    needs_probe: bool,
    upstream_model: String,
    model_connections: Value,
    model_headers: Value,
    provider_connection: Value,
    provider_headers: Value,
    credentials: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in crate::router) struct RouteKey {
    organization_id: i64,
    model: String,
}

/// The first eligible route of a model, with its prices.
#[derive(Clone)]
pub(in crate::router) struct Route {
    id: i64,
    needs_probe: bool,
    target: Arc<ProviderTarget>,
    usage: UsageRoute,
}

/// The stored connection of a route cannot be used.
#[derive(Clone, Copy)]
pub(in crate::router) struct InvalidRoute;

impl From<InvalidRoute> for RouterError {
    fn from(_: InvalidRoute) -> Self {
        Self::ProviderConfiguration("invalid route configuration")
    }
}

pub(in crate::router) type RouteReader = BatchReader<RouteKey, Result<Route, InvalidRoute>>;

async fn resolve_provider(
    db: &DatabaseConnection,
    routes: &RouteReader,
    token: &LlmToken,
    name: &str,
    excluded: &mut Vec<i64>,
    cooldown: std::time::Duration,
) -> Result<SelectedProvider, RouterError> {
    let organization_id =
        i64::try_from(token.organization_id()).map_err(RouterError::InvalidKeyIdentity)?;
    let key = RouteKey {
        organization_id,
        model: name.to_owned(),
    };
    loop {
        let route = if excluded.is_empty() {
            routes.read(key.clone()).await?
        } else {
            // The excluded routes differ between requests, so these reads are not shared.
            read_routes(db, std::slice::from_ref(&key), excluded)
                .await
                .map_err(RouterError::Database)?
                .remove(&key)
        };
        let Some(route) = route else {
            if !excluded.is_empty()
                || db
                    .query_one(
                        routing_query(Expr::val(organization_id), Expr::val(name))
                            .clear_selects()
                            .expr(RouteColumn::Id.into_expr()),
                    )
                    .await
                    .map_err(RouterError::Database)?
                    .is_some()
            {
                return Err(RouterError::RoutesUnavailable);
            }
            return Err(RouterError::RouteNotFound);
        };
        let Route {
            id: route_id,
            needs_probe,
            target,
            usage,
        } = route?;
        let probe = if needs_probe {
            let Some(probe) = Probe::try_claim(db, route_id, cooldown).await? else {
                excluded.push(route_id);
                continue;
            };
            Some(probe)
        } else {
            None
        };
        return Ok(SelectedProvider {
            target,
            route_id,
            probe,
            usage,
        });
    }
}

pub(in crate::router) async fn read_eligible_routes(
    database: DatabaseConnection,
    keys: Vec<RouteKey>,
) -> Result<HashMap<RouteKey, Result<Route, InvalidRoute>>, DbErr> {
    read_routes(&database, &keys, &[]).await
}

/// Reads the first eligible route of each model, with the prices of all of them.
async fn read_routes(
    db: &DatabaseConnection,
    keys: &[RouteKey],
    excluded: &[i64],
) -> Result<HashMap<RouteKey, Result<Route, InvalidRoute>>, DbErr> {
    let [requested, eligible] = ["requested_models", "eligible_route"].map(IntoIden::into_iden);
    let column = |name: &'static str| Expr::col((requested.clone(), name));
    let mut route = routing_query(column("organization_id"), column("model_name"))
        .skip_leased(ROUTE_TABLE, RouteColumn::Id.into_expr());
    route
        .expr_as(column("organization_id"), "organization_id")
        .expr_as(column("model_name"), "model_name")
        .cond_where(
            Condition::any()
                .add(RouteColumn::UnavailableUntil.is_null())
                .add(
                    RouteColumn::UnavailableUntil
                        .into_expr()
                        .lte(statement_timestamp()),
                ),
        );
    if !excluded.is_empty() {
        route.and_where(RouteColumn::Id.is_not_in(excluded.iter().copied()));
    }
    let organizations: Vec<_> = keys.iter().map(|key| key.organization_id).collect();
    let models: Vec<_> = keys.iter().map(|key| key.model.clone()).collect();
    let routes = Query::select()
        .column((eligible.clone(), Asterisk))
        .from_subquery(
            unnest([
                ("organization_id", organizations.into()),
                ("model_name", models.into()),
            ]),
            requested.clone(),
        )
        .join_lateral(JoinType::InnerJoin, route, eligible, Expr::val(true))
        .take();
    let rows = db.query_all(&with_prices(routes)).await?;
    let books = PriceBooks::try_from(rows.as_slice())?;
    let mut routes = HashMap::with_capacity(keys.len());
    for row in &rows {
        // The other rows hold the rates.
        if row.try_get::<Option<i64>>("", "route_id")?.is_none() {
            continue;
        }
        let row = UpstreamRow::from_query_result(row, "")?;
        let id = row.route_id;
        // A request without a readable price is still sent, and its usage is stored unpriced.
        let prices = books
            .route_prices(
                row.organization_id,
                row.price_book_id,
                row.provider_price_book_id,
            )
            .unwrap_or_else(|error| {
                tracing::warn!(%error, route_id = id, "could not read model pricing");
                RoutePrices::default()
            });
        let key = RouteKey {
            organization_id: row.organization_id,
            model: row.model_name.clone(),
        };
        let needs_probe = row.needs_probe;
        let usage = UsageRoute {
            facing_model_revision_id: row.facing_model_revision_id,
            facing_model_id: row.facing_model_id,
            provider_model_id: row.provider_model_id,
            provider_id: row.provider_id,
            price_book_id: row.price_book_id,
            prices,
        };
        let route = ProviderTarget::try_from(row).map(|target| Route {
            id,
            needs_probe,
            target: Arc::new(target),
            usage,
        });
        routes.insert(key, route);
    }
    Ok(routes)
}

fn routing_query(organization_id: Expr, name: Expr) -> SelectStatement {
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
                .and(
                    IntegratedProviderColumn::OrganizationId
                        .into_expr()
                        .eq(organization_id.clone()),
                ),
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
        .expr_as(RouteColumn::Id.into_expr(), "route_id")
        .expr_as(FacingColumn::Id.into_expr(), "facing_model_revision_id")
        .expr_as(FacingColumn::ResourceId.into_expr(), "facing_model_id")
        .expr_as(IntegratedModelColumn::Id.into_expr(), "provider_model_id")
        .expr_as(IntegratedProviderColumn::Id.into_expr(), "provider_id")
        .expr_as(FacingColumn::PriceBookId.into_expr(), "price_book_id")
        .expr_as(
            CatalogModelColumn::PriceBookId.into_expr(),
            "provider_price_book_id",
        )
        .expr_as(RouteColumn::UnavailableUntil.is_not_null(), "needs_probe")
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
        .and_where(FacingColumn::OrganizationId.into_expr().eq(organization_id))
        .and_where(FacingColumn::Name.into_expr().eq(name))
        .and_where(FacingColumn::Enabled.eq(true))
        .order_by_expr(RouteColumn::Priority.into_expr(), Order::Asc)
        .order_by_expr(RouteColumn::Id.into_expr(), Order::Asc)
        .limit(1);
    query
}

impl TryFrom<UpstreamRow> for ProviderTarget {
    type Error = InvalidRoute;

    fn try_from(row: UpstreamRow) -> Result<Self, Self::Error> {
        let UpstreamRow {
            upstream_model,
            model_connections,
            model_headers,
            provider_connection,
            provider_headers,
            credentials,
            ..
        } = row;
        let connections = decode_model_connections(model_connections).map_err(|_| InvalidRoute)?;
        if connections.len() != 1 {
            return Err(InvalidRoute);
        }
        let (protocol, mut connection) = connections.into_iter().next().ok_or(InvalidRoute)?;
        let provider_connection =
            decode_connection(provider_connection).map_err(|_| InvalidRoute)?;
        connection
            .base_url
            .clone_from(&provider_connection.base_url);
        let credential = credentials
            .map(ProviderApiKey::try_from)
            .transpose()
            .map_err(|_| InvalidRoute)?;
        Ok(Self {
            model: upstream_model,
            protocol,
            connection,
            provider_connection,
            model_headers: serde_json::from_value(model_headers).map_err(|_| InvalidRoute)?,
            provider_headers: serde_json::from_value(provider_headers).map_err(|_| InvalidRoute)?,
            credential,
        })
    }
}
