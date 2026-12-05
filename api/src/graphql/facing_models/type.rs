use compallm_core::{
    authorization::{condition::CheckPermission, error::AuthorizationError, policy::Action},
    facing_models::FacingModel as CoreFacingModel,
    persistent::router::RouterRepository as _,
};
use compallm_postgres::repository::router::RouterRepository;
use juniper::{ID, graphql_object};

use crate::{graphql::error::Error, http::authorization::AuthorizationContext};

pub struct FacingModel(pub(super) CoreFacingModel);

#[derive(juniper::GraphQLObject)]
pub struct FacingModelRoute {
    id: ID,
    name: String,
    integrated_model_id: ID,
}

#[graphql_object(context = crate::graphql::GraphqlContext)]
impl FacingModel {
    fn id(&self) -> Option<ID> {
        self.0
            .revision()
            .map(|revision| ID::new(revision.resource_id.to_string()))
    }

    fn name(&self) -> &str {
        &self.0.configuration().name
    }
    fn enabled(&self) -> bool {
        self.0.configuration().enabled
    }
    fn router_id(&self) -> Option<ID> {
        self.0.router_id().map(|id| ID::new(id.to_string()))
    }

    fn replacement_router_ids(&self) -> Vec<ID> {
        self.0
            .rules()
            .iter()
            .filter_map(|rule| rule.router_id.map(|id| ID::new(id.to_string())))
            .collect()
    }

    async fn routes(
        &self,
        router_id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &RouterRepository,
    ) -> Result<Option<Vec<FacingModelRoute>>, Error> {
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
        let id = router_id.parse().map_err(|_| Error::invalid_input())?;
        if !self.owns_router(id) {
            return Ok(None);
        }
        Ok(repository
            .find_by_id(permission.organization_id(), id)
            .await
            .map_err(|_| Error::internal())?
            .map(|router| {
                router
                    .routes()
                    .iter()
                    .map(|route| FacingModelRoute {
                        id: ID::new(route.id().to_string()),
                        name: route.name.clone(),
                        integrated_model_id: ID::new(route.model().id().to_string()),
                    })
                    .collect()
            }))
    }
}

impl FacingModel {
    pub(super) fn owns_router(&self, id: std::num::NonZeroU64) -> bool {
        self.0.router_id() == Some(id)
            || self.0.rules().iter().any(|rule| rule.router_id == Some(id))
    }
}
