use super::Resource;
use crate::{
    authorization::{MemberPermissionError, policy::EntityType},
    integrated::{IntegratedModel, IntegratedProvider},
};
use cedar_policy::RestrictedExpression;
use std::collections::{HashMap, HashSet};

impl TryFrom<&IntegratedProvider> for Resource {
    type Error = MemberPermissionError;
    fn try_from(provider: &IntegratedProvider) -> Result<Self, Self::Error> {
        Self::new(
            EntityType::IntegratedProvider,
            provider.organization_id(),
            provider.id(),
            HashMap::new(),
            HashSet::new(),
        )
    }
}

impl TryFrom<&IntegratedModel> for Resource {
    type Error = MemberPermissionError;
    fn try_from(model: &IntegratedModel) -> Result<Self, Self::Error> {
        let provider = Self::new(
            EntityType::IntegratedProvider,
            model.organization_id(),
            model.provider_id(),
            HashMap::new(),
            HashSet::new(),
        )?;
        let mut resource = Self::new(
            EntityType::IntegratedModel,
            model.organization_id(),
            model.id(),
            HashMap::from([
                (
                    "enabled".into(),
                    RestrictedExpression::new_bool(model.enabled()),
                ),
                (
                    "provider".into(),
                    RestrictedExpression::new_entity_uid(provider.uid.clone()),
                ),
            ]),
            HashSet::from([provider.uid]),
        )?;
        resource.entities.extend(provider.entities);
        Ok(resource)
    }
}
