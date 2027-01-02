use super::{
    authorization::GatewayAuthentication,
    handle_usage::{AttemptUsage, ReceivedUsage},
    select_provider::SelectedProvider,
};
use crate::router::{
    RouterError,
    usage::{FacingModelUsage, ProviderTokenUsage, ProviderUsageStatus, TokenRates, UsageLog},
};
use bytes::Bytes;
use codec::llm::text::component::{CompletionTokensDetails, PromptTokensDetails, ResponseUsage};
use prost::Message;
use sec::{Mut, Read, Res};
use slatedb_grpc::proto::{Mutation, PutMutation, WriteRequest, mutation::Operation};
use std::time::{SystemTime, UNIX_EPOCH};

/// Usage of one client request, held until the client has its response.
#[derive(Default)]
pub(in crate::router) struct UsageRequest {
    id: Option<i64>,
    attempts: Vec<Mutation>,
    facing: Option<FacingModelUsage>,
}

/// Adds the finished attempt to the usage of the request.
pub(in crate::router) async fn record_usage(
    authentication: Read<'_, GatewayAuthentication>,
    selected: Read<'_, Result<SelectedProvider, RouterError>>,
    received: Read<'_, ReceivedUsage>,
    mut attempt: Mut<'_, AttemptUsage>,
    mut request: Mut<'_, UsageRequest>,
) -> Result<(), RouterError> {
    let (Ok(Some(token)), Ok(selected)) = (&*authentication, &*selected) else {
        return Err(RouterError::State("usage has no authorized route"));
    };
    let usage = attempt.0.take();
    let facing_model_usage_id = match request.id {
        Some(id) => id,
        None => *request.id.insert(next_id().await?),
    };
    let id = next_id().await?;
    let attempt_id = next_id().await?;
    let identity = |id| i64::try_from(id).map_err(RouterError::InvalidKeyIdentity);
    let organization_id = identity(token.organization_id())?;
    let user_id = identity(token.user_id())?;
    let api_key_id = identity(token.api_key_id())?;
    let recorded_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .ok_or(RouterError::State("usage timestamp is out of range"))?;
    let route = &selected.usage;
    let error = received.error.take();
    let status = if error.is_some() {
        ProviderUsageStatus::RequestError
    } else {
        ProviderUsageStatus::Succeeded
    };
    let tokens = usage.as_ref();
    let long_writes = tokens.map(ResponseUsage::long_cache_writes);
    let input_tokens = tokens.map(|usage| usage.prompt_tokens);
    let cached_input_tokens = tokens.map(ResponseUsage::cached_tokens);
    let cache_creation_input_tokens = tokens.map(ResponseUsage::cache_write_tokens);
    let cache_creation_1h_input_tokens = long_writes.map(|writes| writes.one_hour);
    let cache_creation_12h_input_tokens = long_writes.map(|writes| writes.twelve_hours);
    let output_tokens = tokens.map(|usage| usage.completion_tokens);
    let reasoning_output_tokens = tokens.and_then(ResponseUsage::reasoning_tokens);
    let total_tokens = tokens.map(|usage| usage.total_tokens);
    // Without a token count, the row keeps the rates of the smallest prompts.
    let prompt_size = input_tokens.unwrap_or_default();
    let rates = route
        .prices
        .provider
        .as_ref()
        .map(|price| TokenRates::from(&price.at(prompt_size)))
        .unwrap_or_default();
    request.attempts.push(put(
        ProviderTokenUsage::KIND,
        [
            organization_id,
            recorded_at_ms,
            user_id,
            route.provider_model_id,
            id,
        ],
        &ProviderTokenUsage {
            id,
            organization_id,
            facing_model_usage_id,
            attempt_id,
            router_route_id: selected.route_id,
            integrated_model_id: route.provider_model_id,
            integrated_provider_id: route.provider_id,
            provider_request_id: None,
            status: status.into(),
            input_usd_per_million_tokens: rates.input,
            output_usd_per_million_tokens: rates.output,
            cached_usd_per_million_tokens: rates.cached,
            cache_creation_usd_per_million_tokens: rates.cache_creation,
            input_tokens,
            cached_input_tokens,
            cache_creation_input_tokens,
            output_tokens,
            reasoning_output_tokens,
            total_tokens,
            user_id,
            api_key_id,
            facing_model_id: route.facing_model_id,
            upstream_model: selected.target.model.clone(),
            recorded_at_ms,
            prompt_tokens_details_json: match usage
                .as_ref()
                .and_then(|usage| usage.prompt_tokens_details.as_ref())
            {
                Some(PromptTokensDetails::Reported(details)) => Some(details.as_ref().to_owned()),
                // The token counts already carry both cache values.
                Some(PromptTokensDetails::Cache { .. }) | None => None,
            },
            completion_tokens_details_json: match usage
                .as_ref()
                .and_then(|usage| usage.completion_tokens_details.as_ref())
            {
                Some(CompletionTokensDetails::Reported(details)) => {
                    Some(details.as_ref().to_owned())
                }
                Some(CompletionTokensDetails::Reasoning { .. }) | None => None,
            },
            timing: usage
                .as_ref()
                .map(|usage| usage.timing.as_deref().copied().unwrap_or_default().into()),
            error,
            cache_creation_1h_input_tokens,
            cache_creation_12h_input_tokens,
            cache_creation_1h_usd_per_million_tokens: rates.cache_creation_1h,
            cache_creation_12h_usd_per_million_tokens: rates.cache_creation_12h,
        },
    ));
    let price = route
        .prices
        .facing
        .as_ref()
        .map(|price| price.at(prompt_size));
    let facing = FacingModelUsage {
        id: facing_model_usage_id,
        organization_id,
        user_id: Some(user_id),
        api_key_id: Some(api_key_id),
        facing_model_revision_id: Some(route.facing_model_revision_id),
        facing_model_id: route.facing_model_id,
        recorded_at_ms,
        input_tokens,
        cached_input_tokens,
        cache_creation_input_tokens,
        output_tokens,
        reasoning_output_tokens,
        total_tokens,
        price_book_id: route.price_book_id,
        price: price.as_ref().map(Into::into),
        status: status.into(),
        cache_creation_1h_input_tokens,
        cache_creation_12h_input_tokens,
    };
    // A later attempt decides how the client request ended.
    request.facing = Some(facing);
    Ok(())
}

/// Hands every attempt and the client request to the usage log as one record.
pub(in crate::router) async fn store_usage(
    log: Res<'_, UsageLog>,
    mut request: Mut<'_, UsageRequest>,
) -> Result<(), RouterError> {
    let Some(facing) = request.facing.take() else {
        return Ok(());
    };
    let mut mutations = std::mem::take(&mut request.attempts);
    mutations.push(put(
        FacingModelUsage::KIND,
        [
            facing.organization_id,
            facing.recorded_at_ms,
            facing.user_id(),
            facing.facing_model_id,
            facing.id,
        ],
        &facing,
    ));
    log.append(&WriteRequest {
        mutations,
        options: None,
    })
}

async fn next_id() -> Result<i64, RouterError> {
    let id = compallm_postgres::next_id()
        .await
        .map_err(RouterError::UsageId)?;
    i64::try_from(id).map_err(|_| RouterError::State("usage ID is out of range"))
}

/// The key fields are the organization, time in milliseconds, user, model, and row ID.
///
/// Time comes second so that one range scan reads any period of an organization.
fn put(kind: u8, fields: [i64; 5], value: &impl Message) -> Mutation {
    // SlateDB orders keys by byte, so big-endian fields keep time ranges scannable.
    let mut key = Vec::with_capacity(2 + size_of_val(&fields));
    key.extend([1, kind]);
    for field in fields {
        key.extend(field.to_be_bytes());
    }
    Mutation {
        operation: Some(Operation::Put(PutMutation {
            key: Some(Bytes::from(key)),
            value: Some(Bytes::from(value.encode_to_vec())),
            ttl: None,
        })),
    }
}
