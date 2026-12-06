use std::collections::HashSet;

use validify::Validate;

use crate::{
    authorization::{
        MemberPermission, MemberPermissionError,
        condition::{CheckPermission, ForAction},
        policy::Action,
    },
    persistent::{DbContext, integrated_provider::IntegratedProviderRepository},
    transaction,
};

use super::{IntegratedModel, IntegratedProvider, ProviderCreationError, validation::invalid};

/// Creates organization-owned connections and their configured models.
///
/// Requires provider and nested-model creation permission in the member's organization.
/// Callers protect credentials before calling. No upstream calls are made.
pub struct CreationService<'a> {
    providers: &'a dyn IntegratedProviderRepository,
}

impl<'a> CreationService<'a> {
    pub fn new(providers: &'a dyn IntegratedProviderRepository) -> Self {
        Self { providers }
    }

    /// Input identities are replaced; the entity carries its encrypted credential.
    pub async fn create(
        &self,
        permission: &MemberPermission,
        provider: IntegratedProvider,
        models: Vec<IntegratedModel>,
    ) -> Result<IntegratedProvider, ProviderCreationError> {
        let mut created = self
            .create_many(permission, vec![(provider, models)])
            .await?;
        Ok(created.remove(0))
    }

    /// One provider uses the connection scope; multiple providers share a transaction.
    pub async fn create_many(
        &self,
        permission: &MemberPermission,
        mut providers: Vec<(IntegratedProvider, Vec<IntegratedModel>)>,
    ) -> Result<Vec<IntegratedProvider>, ProviderCreationError> {
        let organization_id = providers
            .first()
            .ok_or_else(|| invalid("missing_provider"))?
            .0
            .organization_id();
        let mut names = HashSet::new();
        for (provider, models) in &mut providers {
            provider.name = provider.name.trim().to_owned();
            provider.validate()?;
            if models.is_empty() {
                return Err(invalid("missing_enabled_model").into());
            }
            let mut model_names = HashSet::new();
            for model in models.iter_mut() {
                let name = &mut model.catalog_mut().name;
                *name = name.trim().to_owned();
                model.validate()?;
                if !model_names.insert(model.catalog().name.as_str()) {
                    return Err(invalid("duplicate_model").into());
                }
            }
            if provider.organization_id() != organization_id {
                return Err(invalid("organization_mismatch").into());
            }
            if !names.insert(provider.name.clone()) {
                return Err(ProviderCreationError::NameAlreadyExists);
            }
        }

        if organization_id != permission.organization_id() {
            return Err(MemberPermissionError::Denied.into());
        }
        Action::IntegratedProviderCreate.check_permission(permission)?;
        for (provider, models) in &mut providers {
            provider.initialize_id().await?;
            for model in models {
                model.initialize_id(provider).await?;
            }
            provider
                .for_action(Action::IntegratedModelCreate)
                .check_permission(permission)?;
        }

        let db = DbContext::current()?;
        if providers.len() == 1 {
            let (provider, models) = providers.remove(0);
            return Ok(vec![self.providers.insert(provider, &models).await?]);
        }

        transaction!(db, {
            let mut created = Vec::with_capacity(providers.len());
            for (provider, models) in providers {
                created.push(self.providers.insert(provider, &models).await?);
            }
            Ok(created)
        })
    }
}
