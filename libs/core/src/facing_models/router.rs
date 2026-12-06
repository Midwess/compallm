use std::{collections::HashSet, num::NonZeroU64, sync::Arc};

use rust_decimal::Decimal;

use crate::{
    catalog::{Capability, RetryAfterResponseStarted, RetryError, SelectionStrategy},
    integrated::{IntegratedModel, IntegratedProvider},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryPolicy {
    pub errors: Vec<RetryError>,
    pub max_attempts: Option<u32>,
    pub retries_per_target: Option<u32>,
    pub timeout_ms: Option<u32>,
    pub after_response_started: Option<RetryAfterResponseStarted>,
}

#[derive(Clone, Debug)]
pub struct Router {
    id: NonZeroU64,
    organization_id: u64,
    routes: Vec<Route>,
    pub selection_strategy: Option<SelectionStrategy>,
    pub required_capabilities: Vec<Capability>,
    pub retry: RetryPolicy,
}

#[derive(Clone, Debug)]
pub struct Route {
    id: NonZeroU64,
    pub name: String,
    pub priority: Option<i32>,
    pub weight: Option<Decimal>,
    provider: Arc<IntegratedProvider>,
    model: Arc<IntegratedModel>,
}

impl Router {
    pub fn new(id: NonZeroU64, organization_id: u64, routes: Vec<Route>) -> Option<Self> {
        if routes
            .iter()
            .any(|route| route.provider.organization_id() != organization_id)
        {
            return None;
        }
        Some(Self {
            id,
            organization_id,
            routes,
            selection_strategy: None,
            required_capabilities: Vec::new(),
            retry: RetryPolicy::default(),
        })
    }

    pub fn id(&self) -> NonZeroU64 {
        self.id
    }
    pub fn organization_id(&self) -> u64 {
        self.organization_id
    }
    pub fn routes(&self) -> &[Route] {
        &self.routes
    }

    pub fn integrated_providers(&self) -> impl Iterator<Item = &IntegratedProvider> {
        let mut seen = HashSet::new();
        self.routes
            .iter()
            .map(Route::provider)
            .filter(move |provider| seen.insert(provider.id()))
    }

    pub fn integrated_models(&self) -> impl Iterator<Item = &IntegratedModel> {
        let mut seen = HashSet::new();
        self.routes
            .iter()
            .map(Route::model)
            .filter(move |model| seen.insert(model.id()))
    }
}

impl Route {
    pub fn new(
        id: NonZeroU64,
        name: String,
        priority: Option<i32>,
        weight: Option<Decimal>,
        provider: Arc<IntegratedProvider>,
        model: Arc<IntegratedModel>,
    ) -> Option<Self> {
        if model.provider_id() != provider.id()
            || model.organization_id() != provider.organization_id()
        {
            return None;
        }
        Some(Self {
            id,
            name,
            priority,
            weight,
            provider,
            model,
        })
    }

    pub fn id(&self) -> NonZeroU64 {
        self.id
    }
    pub fn provider(&self) -> &IntegratedProvider {
        &self.provider
    }
    pub fn model(&self) -> &IntegratedModel {
        &self.model
    }
}
