use super::{
    authorization::GatewayAuthentication,
    handle_usage::{AttemptUsage, ReceivedUsage},
    select_provider::SelectedProvider,
};
use crate::router::RouterError;
use bytes::Bytes;
use codec::{
    json::JsonView,
    llm::text::component::{PromptTokensDetails, ResponseTiming, ResponseUsage},
};
use compallm_core::{
    authentication::LlmToken,
    catalog::{Price, TokenUsage},
};
use hero::cancellation::{CancellationToken, FutureExtension};
use sec::{Mut, Read, Res};
use serde::Serialize;
use slatedb_grpc::proto::{
    Mutation, PutMutation, WaitForDurabilityRequest, WriteRequest, mutation::Operation,
    slate_db_client::SlateDbClient,
};
use std::{
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(in crate::router) struct UsageStore {
    client: SlateDbClient<Channel>,
}

impl UsageStore {
    pub(in crate::router) fn connect(address: &str) -> io::Result<Self> {
        let uri: http::Uri = address.parse().map_err(io::Error::other)?;
        if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.host().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SLATEDB_ENDPOINT must be an HTTP or HTTPS endpoint",
            ));
        }
        let mut endpoint = Endpoint::from_shared(uri.to_string())
            .map_err(io::Error::other)?
            .connect_timeout(TIMEOUT);
        if uri.scheme_str() == Some("https") {
            endpoint = endpoint
                .tls_config(ClientTlsConfig::new().with_webpki_roots())
                .map_err(io::Error::other)?;
        }
        Ok(Self {
            client: SlateDbClient::new(endpoint.connect_lazy()),
        })
    }
}

#[derive(Default)]
pub(in crate::router) struct UsageRequest {
    id: Option<Uuid>,
    pub(in crate::router) price: Option<Price>,
}

#[derive(Serialize)]
struct Attribution {
    request_id: Uuid,
    attempt_id: Uuid,
    recorded_at_ms: u64,
    organization_id: u64,
    user_id: u64,
    api_key_id: u64,
    facing_model_id: i64,
    provider_model_id: i64,
    provider_id: i64,
    route_id: i64,
}

#[derive(Serialize)]
struct ProviderRecord<'a> {
    #[serde(flatten)]
    attribution: &'a Attribution,
    upstream_model: &'a str,
    delivered: bool,
    usage: TokenUsage,
    prompt_tokens_details: Option<&'a PromptTokensDetails>,
    completion_tokens_details: Option<&'a JsonView>,
    timing: ResponseTiming,
}

#[derive(Serialize)]
struct FacingRecord<'a> {
    #[serde(flatten)]
    attribution: &'a Attribution,
    usage: TokenUsage,
    price_book_id: Option<i64>,
    price: Option<&'a Price>,
    amount_usd: Option<String>,
    estimated: Option<bool>,
}

pub(in crate::router) async fn record_usage(
    store: Res<'_, Option<UsageStore>>,
    authentication: Read<'_, GatewayAuthentication>,
    selected: Read<'_, Result<SelectedProvider, RouterError>>,
    received: Read<'_, ReceivedUsage>,
    mut attempt: Mut<'_, AttemptUsage>,
    mut request: Mut<'_, UsageRequest>,
) -> Result<(), RouterError> {
    let (Some(store), Some(usage)) = (&*store, attempt.0.take()) else {
        return Ok(());
    };
    let (Ok(Some(token)), Ok(selected)) = (&*authentication, &*selected) else {
        return Err(RouterError::State("response usage has no authorized route"));
    };
    let request_id = *request.id.get_or_insert_with(Uuid::new_v4);
    let attribution = Attribution::new(token, selected, request_id)?;
    let delivered = received.delivered.get();
    let tokens = TokenUsage::from(UsageTokens(&usage));
    let provider = ProviderRecord {
        attribution: &attribution,
        upstream_model: &selected.target.model,
        delivered,
        usage: tokens,
        prompt_tokens_details: usage.prompt_tokens_details.as_ref(),
        completion_tokens_details: usage.completion_tokens_details.as_ref(),
        timing: usage.timing,
    };
    let mut mutations = Vec::with_capacity(if delivered { 2 } else { 1 });
    mutations.push(put(
        &attribution,
        b'p',
        attribution.provider_model_id,
        attribution.attempt_id,
        &provider,
    )?);
    if delivered {
        let price = request.price.as_ref();
        let quote = price.and_then(|price| price.quote_text_usage_usd(tokens));
        let facing = FacingRecord {
            attribution: &attribution,
            usage: tokens,
            price_book_id: selected.usage.price_book_id,
            price,
            amount_usd: quote.map(|(amount, _)| amount.normalize().to_string()),
            estimated: quote.map(|(_, estimated)| estimated),
        };
        mutations.push(put(
            &attribution,
            b'f',
            attribution.facing_model_id,
            request_id,
            &facing,
        )?);
    }
    let mut client = store.client.clone();
    let deadline = CancellationToken::current_or_new().child_timeout(TIMEOUT);
    let write = WriteRequest {
        mutations,
        options: None,
    };
    let receipt = client
        .write(write)
        .with_cancel(&deadline)
        .await
        .map_err(|_| RouterError::UsageTimeout)?
        .map_err(|error| RouterError::UsageStorage(Box::new(error)))?
        .into_inner();
    if receipt.sequence_number.is_none() {
        return Err(RouterError::State(
            "usage write receipt has no sequence number",
        ));
    }
    client
        .wait_for_durability(WaitForDurabilityRequest {
            sequence_number: receipt.sequence_number,
        })
        .with_cancel(&deadline)
        .await
        .map_err(|_| RouterError::UsageTimeout)?
        .map_err(|error| RouterError::UsageStorage(Box::new(error)))?;
    Ok(())
}

impl Attribution {
    fn new(
        token: &LlmToken,
        selected: &SelectedProvider,
        request_id: Uuid,
    ) -> Result<Self, RouterError> {
        let recorded_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
            .ok_or(RouterError::State("usage timestamp is out of range"))?;
        Ok(Self {
            request_id,
            attempt_id: Uuid::new_v4(),
            recorded_at_ms,
            organization_id: token.organization_id(),
            user_id: token.user_id(),
            api_key_id: token.api_key_id(),
            facing_model_id: selected.usage.facing_model_id,
            provider_model_id: selected.usage.provider_model_id,
            provider_id: selected.usage.provider_id,
            route_id: selected.route_id,
        })
    }
}

fn put(
    attribution: &Attribution,
    kind: u8,
    model_id: i64,
    id: Uuid,
    value: &impl Serialize,
) -> Result<Mutation, RouterError> {
    let mut key = Vec::with_capacity(50);
    key.extend([1, kind]);
    key.extend(attribution.organization_id.to_be_bytes());
    key.extend(attribution.user_id.to_be_bytes());
    key.extend(model_id.to_be_bytes());
    key.extend(attribution.recorded_at_ms.to_be_bytes());
    key.extend(id.as_bytes());
    let value = serde_json::to_vec(value).map_err(RouterError::UsageEncode)?;
    Ok(Mutation {
        operation: Some(Operation::Put(PutMutation {
            key: Some(Bytes::from(key)),
            value: Some(Bytes::from(value)),
            ttl: None,
        })),
    })
}

struct UsageTokens<'a>(&'a ResponseUsage);

impl From<UsageTokens<'_>> for TokenUsage {
    fn from(UsageTokens(usage): UsageTokens<'_>) -> Self {
        let (cached_input_tokens, cache_creation_input_tokens) = match &usage.prompt_tokens_details
        {
            Some(PromptTokensDetails::Cache {
                cached_tokens,
                cache_creation_tokens,
            }) => (Some(*cached_tokens), Some(*cache_creation_tokens)),
            Some(PromptTokensDetails::Reported(details)) => (
                read_count(details, "cached_tokens"),
                read_count(details, "cache_creation_tokens"),
            ),
            None => (None, None),
        };
        Self {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
            total_tokens: usage.total_tokens,
            cached_input_tokens,
            cache_creation_input_tokens,
            reasoning_output_tokens: usage
                .completion_tokens_details
                .as_ref()
                .and_then(|details| read_count(details, "reasoning_tokens")),
        }
    }
}

fn read_count(details: &JsonView, name: &str) -> Option<u64> {
    let mut found = None;
    for (key, value) in details.borrowed().members()? {
        if key
            .as_str()
            .strip_prefix('"')
            .and_then(|key| key.strip_suffix('"'))
            == Some(name)
        {
            if found.is_some() {
                return None;
            }
            found = Some(value.as_str().parse().ok()?);
        }
    }
    found
}
