use compallm_core::authorization::{
    condition::CheckPermission, error::AuthorizationError, policy::Action,
};
use compallm_postgres::repository::facing_model::FacingModelRepository;
use juniper::ID;

use crate::{
    graphql::{base_type::Payload, error::Error},
    http::authorization::AuthorizationContext,
};

use super::FacingModel;

pub async fn get(
    id: ID,
    authority: &AuthorizationContext,
    repository: &FacingModelRepository,
) -> Result<Option<Payload<FacingModel>>, Error> {
    let permission = authority.member_permission().await?;
    Action::FacingModelRead
        .check_permission(&permission)
        .map_err(AuthorizationError::from)?;
    let id = id.parse().map_err(|_| Error::invalid_input())?;
    Ok(repository
        .find_by_id(permission.organization_id(), id)
        .await
        .map_err(|_| Error::internal())?
        .map(|model| FacingModel(model).into()))
}
