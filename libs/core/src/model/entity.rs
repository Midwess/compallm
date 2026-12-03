use std::{num::NonZeroU64, sync::LazyLock};

use cedar_policy::SchemaFragment;
use hero::distributed_id::{generator::DistributedIdError, try_gen_id};
use rust_decimal::Decimal;

use crate::{
    authorization::{
        SystemPolicy,
        policy::{EntityType, Policy},
    },
    catalog::{
        Capability, EstimatedCostPolicy, RetryAfterResponseStarted, RetryError, SelectionStrategy,
        UnknownCostPolicy,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    organization_id: u64,
    identity: Option<ModelRevision>,
    configuration: ModelConfiguration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelRevision {
    pub resource_id: NonZeroU64,
    pub row_id: NonZeroU64,
    pub revision: NonZeroU64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelConfiguration {
    pub name: String,
    pub enabled: bool,
    pub catalog_id: Option<u64>,
    pub price_book_id: Option<u64>,
    pub selection_strategy: Option<SelectionStrategy>,
    pub required_capabilities: Vec<Capability>,
    pub retry: RetryPolicy,
    pub unknown_cost_policy: Option<UnknownCostPolicy>,
    pub estimated_cost_policy: Option<EstimatedCostPolicy>,
    pub targets: Vec<ModelTarget>,
}

impl ModelConfiguration {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            enabled: true,
            catalog_id: None,
            price_book_id: None,
            selection_strategy: None,
            required_capabilities: Vec::new(),
            retry: RetryPolicy::default(),
            unknown_cost_policy: None,
            estimated_cost_policy: None,
            targets: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryPolicy {
    pub errors: Vec<RetryError>,
    pub max_attempts: Option<u32>,
    pub retries_per_target: Option<u32>,
    pub timeout_ms: Option<u32>,
    pub after_response_started: Option<RetryAfterResponseStarted>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelTarget {
    pub name: String,
    pub provider_id: u64,
    pub installed_model_id: u64,
    pub installed: bool,
    pub model_catalog_id: u64,
    pub priority: Option<i32>,
    pub weight: Option<Decimal>,
    pub enabled: bool,
}

impl Model {
    pub fn new(organization_id: u64, configuration: ModelConfiguration) -> Self {
        Self {
            organization_id,
            identity: None,
            configuration,
        }
    }

    pub fn from_revision(
        organization_id: u64,
        identity: ModelRevision,
        configuration: ModelConfiguration,
    ) -> Self {
        Self {
            organization_id,
            identity: Some(identity),
            configuration,
        }
    }

    pub fn organization_id(&self) -> u64 {
        self.organization_id
    }

    pub fn revision(&self) -> Option<ModelRevision> {
        self.identity
    }

    pub fn configuration(&self) -> &ModelConfiguration {
        &self.configuration
    }

    pub async fn initialize_id(&mut self) -> Result<(), DistributedIdError> {
        let id = loop {
            if let Some(id) = NonZeroU64::new(try_gen_id().await?) {
                break id;
            }
        };
        self.identity = Some(ModelRevision {
            resource_id: id,
            row_id: id,
            revision: NonZeroU64::MIN,
        });
        Ok(())
    }
}

impl SystemPolicy for Model {
    /// Declares logical-model discovery, invocation, and administration separately.
    ///
    /// - `model.read`: list models and inspect organization-visible metadata, capabilities,
    ///   and user-facing prices. It excludes provider credentials and privileged routing.
    /// - `model.create`: create a logical model inside the destination Organization.
    ///   Grants cover all models in the active organization; per-model grants are deferred.
    /// - `model.use`: invoke an available logical model. The grant does not enable a
    ///   disabled model or bypass spending limits, admission, or routing availability.
    /// - `model.configuration.update`: change permitted metadata/availability; pricing and route changes
    ///   additionally require their respective actions.
    /// - `model.route.add`, `model.route.update`, `model.route.remove`: change one binding
    ///   on this Model using `context.providerModel`. Load both endpoints and verify
    ///   same-organization ownership plus upstream-model delegation/compatibility.
    /// - `model.pricing.update`: change organization-facing prices, not upstream costs.
    /// - `model.delete`: delete the logical model through its binding/usage-retention flow.
    ///
    /// Inspecting or managing a disabled model is valid. All checks apply to actual
    /// resources; schema validation cannot enforce availability, quotas, or consistency.
    fn policy() -> SchemaFragment {
        static DEFINITION: LazyLock<SchemaFragment> =
            LazyLock::new(|| Policy::new(EntityType::Model).into());
        DEFINITION.clone()
    }
}
