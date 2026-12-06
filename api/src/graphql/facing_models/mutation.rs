use compallm_core::{
    authorization::{
        condition::{CheckPermission, ForAction},
        error::AuthorizationError,
        policy::Action,
    },
    persistent::{
        facing_model::{FacingModelRepository as _, FacingModelRepositoryError},
        router::RouterRepository as _,
    },
};
use compallm_postgres::repository::{
    facing_model::FacingModelRepository, router::RouterRepository,
};
use juniper::ID;

use crate::{
    graphql::{base_type::Payload, error::Error},
    http::authorization::AuthorizationContext,
};

use super::FacingModel;

pub async fn remove_route(
    facing_model_id: ID,
    router_id: ID,
    route_id: ID,
    authority: &AuthorizationContext,
    models: &FacingModelRepository,
    routers: &RouterRepository,
) -> Result<Payload<FacingModel>, Error> {
    let permission = authority.member_permission().await?;
    for action in [
        Action::FacingModelRead,
        Action::IntegratedProviderRead,
        Action::IntegratedModelRead,
    ] {
        action
            .check_permission(&permission)
            .map_err(AuthorizationError::from)?;
    }
    let org = permission.organization_id();
    let facing_model_id = facing_model_id
        .parse()
        .map_err(|_| Error::invalid_input())?;
    let router_id = router_id.parse().map_err(|_| Error::invalid_input())?;
    let route_id = route_id.parse().map_err(|_| Error::invalid_input())?;
    let model = FacingModel(
        models
            .find_by_id(org, facing_model_id)
            .await
            .map_err(|_| Error::internal())?
            .ok_or_else(Error::facing_model_revision_conflict)?,
    );
    if !model.owns_router(router_id) {
        return Err(Error::facing_model_revision_conflict());
    }
    let router = routers
        .find_by_id(org, router_id)
        .await
        .map_err(|_| Error::internal())?
        .ok_or_else(Error::facing_model_revision_conflict)?;
    let route = router
        .routes()
        .iter()
        .find(|route| route.id() == route_id)
        .ok_or_else(Error::facing_model_revision_conflict)?;
    model
        .0
        .for_action(Action::FacingModelConfigurationUpdate)
        .check_permission(&permission)
        .map_err(AuthorizationError::from)?;
    (&model.0, route.model())
        .for_action(Action::FacingModelRouteRemove)
        .check_permission(&permission)
        .map_err(AuthorizationError::from)?;
    let remaining: Vec<_> = router
        .routes()
        .iter()
        .filter(|route| route.id() != route_id)
        .cloned()
        .collect();
    let revised = models
        .replace_routes(model.0, router_id, &remaining)
        .await
        .map_err(|error| match error {
            FacingModelRepositoryError::RevisionConflict | FacingModelRepositoryError::NotFound => {
                Error::facing_model_revision_conflict()
            }
            _ => Error::internal(),
        })?;
    Ok(FacingModel(revised).into())
}
