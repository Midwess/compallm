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
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityName, EntityTrait,
    ExprTrait, FromQueryResult, IdenStatic, Iterable, JoinType, ModelTrait, QueryFilter,
    QueryOrder, QuerySelect, QueryTrait, RelationTrait,
    sea_query::{Alias, Expr, Query, SelectStatement, extension::postgres::PgFunc},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::HashMap;

type FacingModels = <FacingModelSchema as ModelTrait>::Entity;
type FacingColumn = <FacingModels as EntityTrait>::Column;
type Routers = <RouterSchema as ModelTrait>::Entity;
type RouterColumn = <Routers as EntityTrait>::Column;
type Routes = <RouterRouteSchema as ModelTrait>::Entity;
type RouteColumn = <Routes as EntityTrait>::Column;
type IntegratedModels = <IntegratedModelSchema as ModelTrait>::Entity;
type IntegratedModelColumn = <IntegratedModels as EntityTrait>::Column;
type IntegratedProviders = <IntegratedProviderSchema as ModelTrait>::Entity;
type IntegratedProviderColumn = <IntegratedProviders as EntityTrait>::Column;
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

#[derive(FromQueryResult)]
struct RoutingRow {
    #[sea_orm(nested(prefix = "model_"))]
    model: FacingModelSchema,
    #[sea_orm(nested)]
    member: MemberRow,
}

#[derive(FromQueryResult)]
struct MemberRow {
    #[sea_orm(nested(prefix = "member_"))]
    membership: OrganizationMemberSchema,
    groups: Option<Value>,
    assignments: Option<Value>,
    roles: Option<Value>,
}

#[derive(FromQueryResult)]
struct UpstreamRow {
    upstream_model: String,
    model_connections: Value,
    model_headers: Value,
    provider_connection: Value,
    provider_headers: Value,
    credentials: Option<String>,
}

#[derive(Deserialize)]
#[serde(remote = "OrganizationGroupSchema")]
struct GroupFields {
    organization_id: i64,
    id: i64,
    name: String,
    description: String,
}

#[derive(Deserialize)]
struct GroupRecord(#[serde(with = "GroupFields")] OrganizationGroupSchema);

#[derive(Deserialize)]
#[serde(remote = "OrganizationRoleSchema")]
struct RoleFields {
    organization_id: i64,
    id: i64,
    name: String,
    description: String,
    cedar_source: String,
    org_owner: bool,
    default_member: bool,
}

#[derive(Deserialize)]
struct RoleRecord(#[serde(with = "RoleFields")] OrganizationRoleSchema);

#[derive(Deserialize)]
struct RoleAssignment {
    group_id: i64,
    role_id: i64,
}

pub(super) async fn resolve_provider(
    db: &DatabaseConnection,
    token: &LlmToken,
    name: &str,
) -> Result<ProviderTarget, ResponseString> {
    let unavailable = ResponseString::ServiceUnavailable;
    let organization = i64::try_from(token.organization_id()).map_err(|_| unavailable)?;
    let user = i64::try_from(token.user_id()).map_err(|_| unavailable)?;
    let query = routing_query(organization, user, name);
    let rows = db.query_all(&query).await.map_err(|_| unavailable)?;
    let [row] = rows.as_slice() else {
        return Err(ResponseString::NotFound);
    };
    let RoutingRow { model, member } =
        RoutingRow::from_query_result(row, "").map_err(|_| unavailable)?;
    if !model.enabled {
        return Err(ResponseString::NotFound);
    }
    let model = FacingModel::try_from(model).map_err(|_| unavailable)?;
    let member = OrganizationMember::try_from(member)?;
    let permission = MemberPermission::try_from(&member).map_err(|_| unavailable)?;
    (&model)
        .for_action(Action::FacingModelUse)
        .check_permission(&permission)
        .map_err(|_| ResponseString::NotFound)?;

    ProviderTarget::try_from(UpstreamRow::from_query_result(row, "").map_err(|_| unavailable)?)
}

fn matching_models(organization: i64, name: &str) -> SelectStatement {
    let newer = Alias::new("newer");
    let current = Alias::new("facing_models");
    let newer_revision = Query::select()
        .expr(Expr::val(1))
        .from_as(FacingModels::default().table_ref(), newer.clone())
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
    FacingModels::find()
        .filter(FacingColumn::OrganizationId.eq(organization))
        .filter(Expr::exists(newer_revision).not())
        .filter(
            Condition::any()
                .add(FacingColumn::ResourceKey.eq(name))
                .add(FacingColumn::Name.eq(name)),
        )
        .limit(2)
        .into_query()
}

fn routing_query(organization: i64, user: i64, name: &str) -> SelectStatement {
    let model = "matched_model";
    let member = "active_member";
    let route = "first_route";
    let member_groups = GroupMembers::find()
        .select_only()
        .column(GroupMemberColumn::GroupId)
        .filter(GroupMemberColumn::OrganizationId.eq(organization))
        .filter(GroupMemberColumn::UserId.eq(user))
        .into_query();
    let groups = Groups::find()
        .filter(GroupColumn::OrganizationId.eq(organization))
        .filter(GroupColumn::Id.in_subquery(member_groups.clone()))
        .into_query();
    let assignments = GroupRoles::find()
        .filter(GroupRoleColumn::OrganizationId.eq(organization))
        .filter(GroupRoleColumn::GroupId.in_subquery(member_groups));
    let assigned_roles = assignments
        .clone()
        .select_only()
        .column(GroupRoleColumn::RoleId)
        .into_query();
    let roles = Roles::find()
        .filter(RoleColumn::OrganizationId.eq(organization))
        .filter(
            Condition::any()
                .add(
                    RoleColumn::Id
                        .into_expr()
                        .eq(Expr::col((member, MemberColumn::RoleId))),
                )
                .add(RoleColumn::Id.in_subquery(assigned_roles)),
        )
        .into_query();
    let mut query = Query::select();
    query
        .from_subquery(matching_models(organization, name), model)
        .join_subquery(
            JoinType::InnerJoin,
            active_member(organization, user),
            member,
            Expr::val(true),
        )
        .join_lateral(
            JoinType::LeftJoin,
            first_route(model),
            route,
            Expr::val(true),
        )
        .join(
            JoinType::LeftJoin,
            IntegratedModels::default().table_ref(),
            IntegratedModelColumn::Id
                .into_expr()
                .eq(Expr::col((route, RouteColumn::IntegratedModelId)))
                .and(IntegratedModelColumn::Enabled.eq(true)),
        )
        .join(
            JoinType::LeftJoin,
            IntegratedProviders::default().table_ref(),
            IntegratedProviderColumn::Id
                .into_expr()
                .eq(IntegratedModelColumn::IntegratedProviderId.into_expr())
                .and(IntegratedProviderColumn::OrganizationId.eq(organization)),
        )
        .join(
            JoinType::LeftJoin,
            CatalogModels::default().table_ref(),
            CatalogModelColumn::Id
                .into_expr()
                .eq(IntegratedModelColumn::ModelCatalogId.into_expr()),
        )
        .join(
            JoinType::LeftJoin,
            CatalogProviders::default().table_ref(),
            CatalogProviderColumn::Id
                .into_expr()
                .eq(IntegratedProviderColumn::ProviderCatalogId.into_expr()),
        )
        .expr_as(json_rows(groups), "groups")
        .expr_as(json_rows(assignments.into_query()), "assignments")
        .expr_as(json_rows(roles), "roles")
        .expr_as(
            CatalogModelColumn::UpstreamModelId.into_expr(),
            "upstream_model",
        )
        .expr_as(
            CatalogModelColumn::Connections.into_expr(),
            "model_connections",
        )
        .expr_as(CatalogModelColumn::Headers.into_expr(), "model_headers")
        .expr_as(
            CatalogProviderColumn::Connection.into_expr(),
            "provider_connection",
        )
        .expr_as(
            CatalogProviderColumn::Headers.into_expr(),
            "provider_headers",
        )
        .expr_as(
            IntegratedProviderColumn::Credentials.into_expr(),
            "credentials",
        );
    for column in FacingColumn::iter() {
        query.expr_as(
            Expr::col((model, column)),
            format!("model_{}", column.as_str()),
        );
    }
    for column in MemberColumn::iter() {
        query.expr_as(
            Expr::col((member, column)),
            format!("member_{}", column.as_str()),
        );
    }
    query
}

fn first_route(model: &'static str) -> SelectStatement {
    let mut route = Routes::find()
        .select_only()
        .column(RouteColumn::IntegratedModelId)
        .filter(
            RouterColumn::Id
                .into_expr()
                .eq(Expr::col((model, FacingColumn::RouterId))),
        )
        .filter(
            RouterColumn::OrganizationId
                .into_expr()
                .eq(Expr::col((model, FacingColumn::OrganizationId))),
        )
        .filter(
            RouterColumn::FacingModelRevisionId
                .into_expr()
                .eq(Expr::col((model, FacingColumn::Id))),
        )
        .order_by_asc(RouteColumn::Priority)
        .order_by_asc(RouteColumn::Id)
        .limit(1)
        .into_query();
    route.join(
        JoinType::InnerJoin,
        Routers::default().table_ref(),
        RouterColumn::Id
            .into_expr()
            .eq(RouteColumn::RouterId.into_expr()),
    );
    route
}

fn active_member(organization: i64, user: i64) -> SelectStatement {
    Members::find_by_id((organization, user))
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
        .into_query()
}

fn json_rows(query: SelectStatement) -> Expr {
    Query::select()
        .from_subquery(query, "records")
        .expr(PgFunc::json_agg(Expr::col("records")))
        .to_owned()
        .into()
}

fn decode_rows<T: DeserializeOwned>(value: Option<Value>) -> Result<Vec<T>, ResponseString> {
    value.map_or_else(
        || Ok(Vec::new()),
        |value| serde_json::from_value(value).map_err(|_| ResponseString::ServiceUnavailable),
    )
}

impl TryFrom<MemberRow> for OrganizationMember {
    type Error = ResponseString;

    fn try_from(row: MemberRow) -> Result<Self, Self::Error> {
        let MemberRow {
            membership,
            groups,
            assignments,
            roles,
        } = row;
        let unavailable = ResponseString::ServiceUnavailable;
        let roles = decode_rows::<RoleRecord>(roles)?
            .into_iter()
            .map(|RoleRecord(row)| {
                let id = row.id;
                Role::try_from(row).map(|role| (id, role))
            })
            .collect::<Result<HashMap<_, _>, _>>()
            .map_err(|_| unavailable)?;
        let direct_role = roles.get(&membership.role_id).cloned().ok_or(unavailable)?;
        let mut member =
            Self::from(MappedMember::try_from((membership, direct_role)).map_err(|_| unavailable)?);
        let mut roles_by_group = HashMap::<i64, Vec<Role>>::new();
        for assignment in decode_rows::<RoleAssignment>(assignments)? {
            let role = roles.get(&assignment.role_id).cloned().ok_or(unavailable)?;
            roles_by_group
                .entry(assignment.group_id)
                .or_default()
                .push(role);
        }
        for GroupRecord(group) in decode_rows::<GroupRecord>(groups)? {
            let roles = roles_by_group.remove(&group.id).unwrap_or_default();
            member.groups.push(Group::from(
                MappedGroup::try_from((group, roles)).map_err(|_| unavailable)?,
            ));
        }
        Ok(member)
    }
}

impl TryFrom<UpstreamRow> for ProviderTarget {
    type Error = ResponseString;

    fn try_from(row: UpstreamRow) -> Result<Self, Self::Error> {
        let UpstreamRow {
            upstream_model,
            model_connections,
            model_headers,
            provider_connection,
            provider_headers,
            credentials,
        } = row;
        let unavailable = ResponseString::ServiceUnavailable;
        let connections = decode_model_connections(model_connections).map_err(|_| unavailable)?;
        if connections.len() != 1 {
            return Err(unavailable);
        }
        let (protocol, mut connection) = connections.into_iter().next().ok_or(unavailable)?;
        let provider_connection =
            decode_connection(provider_connection).map_err(|_| unavailable)?;
        connection
            .base_url
            .clone_from(&provider_connection.base_url);
        let credential = credentials
            .map(ProviderApiKey::try_from)
            .transpose()
            .map_err(|_| unavailable)?;
        Ok(Self {
            model: upstream_model,
            protocol,
            connection,
            provider_connection,
            model_headers: serde_json::from_value(model_headers).map_err(|_| unavailable)?,
            provider_headers: serde_json::from_value(provider_headers).map_err(|_| unavailable)?,
            credential,
        })
    }
}
