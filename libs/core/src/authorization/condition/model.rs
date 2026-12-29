use super::Resource;
use crate::{
    authorization::{MemberPermissionError, policy::EntityType},
    facing_models::FacingModel,
};
use cedar_policy::RestrictedExpression;
use std::collections::{HashMap, HashSet};

impl TryFrom<&FacingModel> for Resource {
    type Error = MemberPermissionError;
    fn try_from(model: &FacingModel) -> Result<Self, Self::Error> {
        Self::new(
            EntityType::FacingModel,
            model.organization_id(),
            model.id().map_or(0, std::num::NonZeroU64::get),
            HashMap::from([(
                "enabled".into(),
                RestrictedExpression::new_bool(model.configuration().enabled),
            )]),
            HashSet::new(),
        )
    }
}
