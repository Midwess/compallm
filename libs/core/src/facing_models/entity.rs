use std::{num::NonZeroU64, sync::LazyLock};

use cedar_policy::SchemaFragment;
use hero::distributed_id::{generator::DistributedIdError, try_gen_id};

use crate::{
    authorization::{
        SystemPolicy,
        policy::{EntityType, Policy},
    },
    catalog::{EstimatedCostPolicy, ProxyPatch, UnknownCostPolicy},
};

#[derive(Clone, Debug)]
pub struct FacingModel {
    organization_id: u64,
    identity: Option<FacingModelRevision>,
    configuration: FacingModelConfiguration,
    router_id: Option<NonZeroU64>,
    rules: Vec<FacingModelRule>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FacingModelRevision {
    pub resource_id: NonZeroU64,
    pub row_id: NonZeroU64,
    pub revision: NonZeroU64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacingModelConfiguration {
    pub name: String,
    pub enabled: bool,
    pub catalog_id: Option<u64>,
    pub price_book_id: Option<u64>,
    pub unknown_cost_policy: Option<UnknownCostPolicy>,
    pub estimated_cost_policy: Option<EstimatedCostPolicy>,
}

impl FacingModelConfiguration {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            enabled: true,
            catalog_id: None,
            price_book_id: None,
            unknown_cost_policy: None,
            estimated_cost_policy: None,
        }
    }
}

impl FacingModel {
    pub fn new(organization_id: u64, configuration: FacingModelConfiguration) -> Self {
        Self {
            organization_id,
            identity: None,
            configuration,
            router_id: None,
            rules: Vec::new(),
        }
    }

    pub fn from_revision(
        organization_id: u64,
        identity: FacingModelRevision,
        configuration: FacingModelConfiguration,
    ) -> Self {
        Self {
            organization_id,
            identity: Some(identity),
            configuration,
            router_id: None,
            rules: Vec::new(),
        }
    }

    pub fn with_routing(mut self, router_id: NonZeroU64, rules: Vec<FacingModelRule>) -> Self {
        self.router_id = Some(router_id);
        self.rules = rules;
        self
    }

    pub fn router_id(&self) -> Option<NonZeroU64> {
        self.router_id
    }
    pub fn rules(&self) -> &[FacingModelRule] {
        &self.rules
    }

    pub fn organization_id(&self) -> u64 {
        self.organization_id
    }

    pub fn revision(&self) -> Option<FacingModelRevision> {
        self.identity
    }

    pub fn configuration(&self) -> &FacingModelConfiguration {
        &self.configuration
    }

    pub async fn initialize_id(&mut self) -> Result<(), DistributedIdError> {
        let id = loop {
            if let Some(id) = NonZeroU64::new(try_gen_id().await?) {
                break id;
            }
        };
        self.router_id = Some(id);
        self.identity = Some(FacingModelRevision {
            resource_id: id,
            row_id: id,
            revision: NonZeroU64::MIN,
        });
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct FacingModelRule {
    pub name: String,
    pub condition: String,
    pub priority: i32,
    pub changes: ProxyPatch,
    pub price_book_id: Option<u64>,
    pub router_id: Option<NonZeroU64>,
}

impl SystemPolicy for FacingModel {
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
    ///   on this FacingModel using `context.providerModel`. Load both endpoints and verify
    ///   same-organization ownership plus upstream-model delegation/compatibility.
    /// - `model.pricing.update`: change organization-facing prices, not upstream costs.
    /// - `model.delete`: delete the logical model through its binding/usage-retention flow.
    ///
    /// Inspecting or managing a disabled model is valid. All checks apply to actual
    /// resources; schema validation cannot enforce availability, quotas, or consistency.
    fn policy() -> SchemaFragment {
        static DEFINITION: LazyLock<SchemaFragment> =
            LazyLock::new(|| Policy::new(EntityType::FacingModel).into());
        DEFINITION.clone()
    }
}
