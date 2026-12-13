use super::response_string::ResponseString;
use compallm_core::{
    authentication::LlmToken,
    authorization::{
        MemberPermission,
        condition::{CheckPermission, ForAction},
        policy::Action,
    },
    catalog::configuration::{Connection, Headers, Protocol},
    facing_models::FacingModel,
    integrated::ProviderApiKey,
    organization::{Group, OrganizationMember, Role},
};
use compallm_postgres::{
    catalog::{
        CatalogModelSchema, CatalogProviderSchema,
        assembly::{decode_connection, decode_model_connections},
    },
    mappers::{organization_member::MappedMember, role::MappedGroup},
    schema::{
        FacingModelSchema, IntegratedModelSchema, IntegratedProviderSchema,
        OrganizationGroupMemberSchema, OrganizationGroupRoleSchema, OrganizationGroupSchema,
        OrganizationMemberSchema, OrganizationRoleSchema, OrganizationSchema,
        OrganizationStatusSchema, RouterRouteSchema, RouterSchema, UserSchema, UserStatusSchema,
    },
};
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, ExprTrait, JoinType, ModelTrait,
    QueryFilter, QueryOrder, QuerySelect, QueryTrait, RelationTrait,
    sea_query::{Alias, Expr, Query},
};
use serde_json::Value;
use std::collections::HashMap;

type FacingModels = <FacingModelSchema as ModelTrait>::Entity;
type FacingColumn = <FacingModels as EntityTrait>::Column;
type Routers = <RouterSchema as ModelTrait>::Entity;
type RouterColumn = <Routers as EntityTrait>::Column;
type Routes = <RouterRouteSchema as ModelTrait>::Entity;
type RouteColumn = <Routes as EntityTrait>::Column;
type IntegratedModels = <IntegratedModelSchema as ModelTrait>::Entity;
type IntegratedProviders = <IntegratedProviderSchema as ModelTrait>::Entity;
type CatalogModels = <CatalogModelSchema as ModelTrait>::Entity;
type CatalogModelColumn = <CatalogModels as EntityTrait>::Column;
type CatalogProviders = <CatalogProviderSchema as ModelTrait>::Entity;
type CatalogProviderColumn = <CatalogProviders as EntityTrait>::Column;

type Members = <OrganizationMemberSchema as ModelTrait>::Entity;
type MemberColumn = <Members as EntityTrait>::Column;
type Organizations = <OrganizationSchema as ModelTrait>::Entity;
type OrganizationColumn = <Organizations as EntityTrait>::Column;
type Users = <UserSchema as ModelTrait>::Entity;
type UserColumn = <Users as EntityTrait>::Column;
type GroupMembers = <OrganizationGroupMemberSchema as ModelTrait>::Entity;
type GroupMemberColumn = <GroupMembers as EntityTrait>::Column;
type Groups = <OrganizationGroupSchema as ModelTrait>::Entity;
type GroupColumn = <Groups as EntityTrait>::Column;
type GroupRoles = <OrganizationGroupRoleSchema as ModelTrait>::Entity;
type GroupRoleColumn = <GroupRoles as EntityTrait>::Column;
type Roles = <OrganizationRoleSchema as ModelTrait>::Entity;
type RoleColumn = <Roles as EntityTrait>::Column;

pub(super) struct ProviderTarget {
    pub(super) model: String,
    pub(super) protocol: Protocol,
    pub(super) connection: Connection,
    pub(super) provider_connection: Connection,
    pub(super) model_headers: Headers,
    pub(super) provider_headers: Headers,
    pub(super) credential: Option<ProviderApiKey>,
}

pub(super) async fn resolve_provider(
    db: &DatabaseConnection,
    token: &LlmToken,
    name: &str,
) -> Result<ProviderTarget, ResponseString> {
    let unavailable = ResponseString::ServiceUnavailable;
    let organization = i64::try_from(token.organization_id()).map_err(|_| unavailable)?;
    let user = i64::try_from(token.user_id()).map_err(|_| unavailable)?;
    let newer = Alias::new("newer");
    let current = Alias::new("facing_models");
    let newer_revision = Query::select()
        .expr(Expr::val(1))
        .from_as(FacingModels::default(), newer.clone())
        .and_where(Expr::col((newer.clone(), FacingColumn::OrganizationId)).eq(organization))
        .and_where(
            Expr::col((newer.clone(), FacingColumn::ResourceId))
                .eq(Expr::col((current.clone(), FacingColumn::ResourceId))),
        )
        .and_where(
            Expr::col((newer, FacingColumn::Revision))
                .gt(Expr::col((current, FacingColumn::Revision))),
        )
        .to_owned();
    let latest = FacingModels::find()
        .filter(FacingColumn::OrganizationId.eq(organization))
        .filter(Expr::exists(newer_revision).not());
    let mut models = latest
        .clone()
        .filter(
            Condition::any()
                .add(FacingColumn::ResourceKey.eq(name))
                .add(FacingColumn::Name.eq(name)),
        )
        .limit(2)
        .all(db)
        .await
        .map_err(|_| unavailable)?;
    if models.len() != 1 || !models[0].enabled {
        return Err(ResponseString::NotFound);
    }
    let Some(model) = models.pop() else {
        return Err(ResponseString::NotFound);
    };
    let identity = model.id;
    let router = model.router_id;
    let model = FacingModel::try_from(model).map_err(|_| unavailable)?;
    let member = load_member(db, organization, user).await?;
    let permission = MemberPermission::try_from(&member).map_err(|_| unavailable)?;
    (&model)
        .for_action(Action::FacingModelUse)
        .check_permission(&permission)
        .map_err(|_| ResponseString::NotFound)?;

    let current_revision = latest
        .select_only()
        .column(FacingColumn::Id)
        .filter(FacingColumn::Id.eq(identity))
        .into_query();
    let current_router = Routers::find_by_id(router)
        .select_only()
        .column(RouterColumn::Id)
        .filter(RouterColumn::OrganizationId.eq(organization))
        .filter(RouterColumn::FacingModelRevisionId.in_subquery(current_revision))
        .into_query();
    let route = Routes::find()
        .filter(RouteColumn::RouterId.in_subquery(current_router.clone()))
        .order_by_asc(RouteColumn::Priority)
        .order_by_asc(RouteColumn::Id)
        .one(db)
        .await
        .map_err(|_| unavailable)?
        .ok_or(unavailable)?;
    let model = IntegratedModels::find_by_id(route.integrated_model_id)
        .one(db)
        .await
        .map_err(|_| unavailable)?
        .filter(|model| model.enabled)
        .ok_or(unavailable)?;
    let provider = IntegratedProviders::find_by_id(model.integrated_provider_id)
        .one(db)
        .await
        .map_err(|_| unavailable)?
        .filter(|provider| provider.organization_id == organization)
        .ok_or(unavailable)?;

    let (model, connections, model_headers) = CatalogModels::find_by_id(model.model_catalog_id)
        .select_only()
        .column(CatalogModelColumn::UpstreamModelId)
        .column(CatalogModelColumn::Connections)
        .column(CatalogModelColumn::Headers)
        .into_tuple::<(String, Value, Value)>()
        .one(db)
        .await
        .map_err(|_| unavailable)?
        .ok_or(unavailable)?;
    let (provider_connection, provider_headers) =
        CatalogProviders::find_by_id(provider.provider_catalog_id)
            .select_only()
            .column(CatalogProviderColumn::Connection)
            .column(CatalogProviderColumn::Headers)
            .into_tuple::<(Value, Value)>()
            .one(db)
            .await
            .map_err(|_| unavailable)?
            .ok_or(unavailable)?;
    let connections = decode_model_connections(connections).map_err(|_| unavailable)?;
    if connections.len() != 1 {
        return Err(unavailable);
    }
    let (protocol, mut connection) = connections.into_iter().next().ok_or(unavailable)?;
    let provider_connection = decode_connection(provider_connection).map_err(|_| unavailable)?;
    connection
        .base_url
        .clone_from(&provider_connection.base_url);
    let credential = provider
        .credentials
        .map(ProviderApiKey::try_from)
        .transpose()
        .map_err(|_| unavailable)?;
    if Routers::find_by_id(router)
        .filter(RouterColumn::Id.in_subquery(current_router))
        .one(db)
        .await
        .map_err(|_| unavailable)?
        .is_none()
    {
        return Err(unavailable);
    }
    Ok(ProviderTarget {
        model,
        protocol,
        connection,
        provider_connection,
        model_headers: serde_json::from_value(model_headers).map_err(|_| unavailable)?,
        provider_headers: serde_json::from_value(provider_headers).map_err(|_| unavailable)?,
        credential,
    })
}

async fn load_member(
    db: &DatabaseConnection,
    organization: i64,
    user: i64,
) -> Result<OrganizationMember, ResponseString> {
    let unavailable = ResponseString::ServiceUnavailable;
    let member = Members::find_by_id((organization, user))
        .join(
            JoinType::InnerJoin,
            <Members as EntityTrait>::Relation::Organizations.def(),
        )
        .join(
            JoinType::InnerJoin,
            <Members as EntityTrait>::Relation::Users.def(),
        )
        .filter(MemberColumn::Status.eq(UserStatusSchema::Active))
        .filter(OrganizationColumn::Status.eq(OrganizationStatusSchema::Active))
        .filter(UserColumn::Status.eq(UserStatusSchema::Active))
        .one(db)
        .await
        .map_err(|_| unavailable)?
        .ok_or(ResponseString::NotFound)?;
    let member_groups = GroupMembers::find()
        .select_only()
        .column(GroupMemberColumn::GroupId)
        .filter(GroupMemberColumn::OrganizationId.eq(organization))
        .filter(GroupMemberColumn::UserId.eq(user));
    let groups = Groups::find()
        .filter(GroupColumn::OrganizationId.eq(organization))
        .filter(GroupColumn::Id.in_subquery(member_groups.clone().into_query()))
        .all(db)
        .await
        .map_err(|_| unavailable)?;
    let group_roles = GroupRoles::find()
        .filter(GroupRoleColumn::OrganizationId.eq(organization))
        .filter(GroupRoleColumn::GroupId.in_subquery(member_groups.into_query()))
        .all(db)
        .await
        .map_err(|_| unavailable)?;
    let role_ids = std::iter::once(member.role_id)
        .chain(group_roles.iter().map(|assignment| assignment.role_id));
    let roles = Roles::find()
        .filter(RoleColumn::OrganizationId.eq(organization))
        .filter(RoleColumn::Id.is_in(role_ids))
        .all(db)
        .await
        .map_err(|_| unavailable)?;
    let roles = roles
        .into_iter()
        .map(|row| {
            let id = row.id;
            Role::try_from(row).map(|role| (id, role))
        })
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(|_| unavailable)?;
    let direct_role = roles.get(&member.role_id).cloned().ok_or(unavailable)?;
    let mut mapped = OrganizationMember::from(
        MappedMember::try_from((member, direct_role)).map_err(|_| unavailable)?,
    );
    let mut roles_by_group = HashMap::<i64, Vec<Role>>::new();
    for assignment in group_roles {
        let role = roles.get(&assignment.role_id).cloned().ok_or(unavailable)?;
        roles_by_group
            .entry(assignment.group_id)
            .or_default()
            .push(role);
    }
    for group in groups {
        let roles = roles_by_group.remove(&group.id).unwrap_or_default();
        mapped.groups.push(Group::from(
            MappedGroup::try_from((group, roles)).map_err(|_| unavailable)?,
        ));
    }
    Ok(mapped)
}
