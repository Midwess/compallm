use compallm_core::{
    authentication::{Session, UserAccessToken},
    authorization::{MemberPermission, PolicySnapshot},
    catalog::configuration::Protocol,
    persistent::{DbContext, organization::OrganizationRepository as _},
};
use compallm_postgres::{
    catalog::repository::{CatalogRepository, CatalogScope},
    postgres_connection::PostgresConnection,
};
use sea_orm::{Database, EntityTrait, ModelTrait};
use std::{sync::Arc, time::Duration};

#[tokio::test]
#[ignore = "requires PERSONAL_CATALOG_TEST_URL with all migrations applied to an isolated database"]
async fn private_templates_layer_reset_and_preserve_independent_commits() -> anyhow::Result<()> {
    let pool = Arc::new(Database::connect(std::env::var("PERSONAL_CATALOG_TEST_URL")?).await?);
    let root = DbContext::new(Arc::new(PostgresConnection::new(pool.clone())));
    type Members = <compallm_postgres::OrganizationMemberSchema as ModelTrait>::Entity;
    let member = Members::find()
        .one(pool.as_ref())
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing membership"))?;
    let repository = compallm_postgres::repository::organization::OrganizationRepository;
    let (member, _) = root
        .scope(repository.find_membership(member.organization_id as u64, member.user_id as u64))
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing active membership"))?;
    let actor = UserAccessToken::new(
        Session {
            id: 1,
            user_id: member.user_id,
            organization_id: member.organization_id,
            authorization_version: 1,
            expires_at: compallm_utils::time::unix_timestamp() + 3600,
            last_seen_at: compallm_utils::time::unix_timestamp(),
            revoked_at: None,
            metadata: Default::default(),
        },
        PolicySnapshot::new(&member)?,
        Duration::from_secs(3600),
    )?;
    let scope = CatalogScope {
        organization_id: member.organization_id,
        user_id: member.user_id,
    };
    let permission = Arc::new(MemberPermission::try_from(actor)?);
    let personal = root
        .fresh()?
        .restrict(async move { Ok::<_, std::convert::Infallible>(permission) })?;
    let catalog = CatalogRepository;
    let original = root
        .scope(async { Ok::<_, anyhow::Error>(catalog.model("openai", "gpt-4o", None).await?) })
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing ready fixture"))?;
    let base = root
        .scope(async { Ok::<_, anyhow::Error>(catalog.global_row("openai", "gpt-4o").await?) })
        .await?
        .unwrap()
        .row_id;
    let mut named = original.clone();
    named.name = "private-name".into();
    personal
        .scope(async {
            Ok::<_, anyhow::Error>(
                catalog
                    .save_personal(named, scope, Some(base), &["name".into()])
                    .await?,
            )
        })
        .await?;
    assert_eq!(
        personal
            .scope(async {
                Ok::<_, anyhow::Error>(catalog.model("openai", "gpt-4o", Some(scope)).await?)
            })
            .await?
            .unwrap()
            .name,
        "private-name"
    );
    assert_eq!(
        root.scope(async {
            Ok::<_, anyhow::Error>(catalog.model("openai", "gpt-4o", None).await?)
        })
        .await?
        .unwrap()
        .name,
        original.name
    );
    let catalog_page = personal
        .scope(async {
            Ok::<_, anyhow::Error>(
                catalog
                    .list(
                        Box::new(compallm_query::Query::default()),
                        compallm_query::Pagination {
                            first: Some(20),
                            ..Default::default()
                        },
                        vec![compallm_query::OrderBy {
                            field: "name".into(),
                            direction: compallm_query::OrderByDirection::AscNullsLast,
                        }],
                        "private-catalog-check",
                        Some("private-name"),
                    )
                    .await?,
            )
        })
        .await?;
    assert!(catalog_page.edges.is_empty());
    let mut stale = original.clone();
    stale.headers.insert("x-test".into(), "value".into());
    personal
        .scope(async {
            Ok::<_, anyhow::Error>(
                catalog
                    .save_personal(stale, scope, Some(base), &["headers".into()])
                    .await?,
            )
        })
        .await?;
    let value = personal
        .scope(async {
            Ok::<_, anyhow::Error>(catalog.model("openai", "gpt-4o", Some(scope)).await?)
        })
        .await?
        .unwrap();
    assert_eq!(value.name, "private-name");
    assert_eq!(value.headers["x-test"], "value");
    let mut limits = value.clone();
    limits.set_token_limits(Some(256000), Some(200000), Some(64000), Some(&original));
    limits.validate_configuration()?;
    personal
        .scope(async {
            Ok::<_, anyhow::Error>(
                catalog
                    .save_personal(limits, scope, Some(base), &["limits".into()])
                    .await?,
            )
        })
        .await?;
    let value = personal
        .scope(async {
            Ok::<_, anyhow::Error>(catalog.model("openai", "gpt-4o", Some(scope)).await?)
        })
        .await?
        .unwrap();
    assert_eq!(value.limits.context_tokens, Some(256000));
    assert_eq!(
        value.text.input.configuration().unwrap().max_tokens,
        Some(200000)
    );
    let mut priced = value.clone();
    priced.set_input_price(Some("1.25".parse()?), Some(&original));
    priced.set_cached_price(Some("0.25".parse()?), Some(&original))?;
    priced.validate_configuration()?;
    let priced = personal
        .scope(async {
            Ok::<_, anyhow::Error>(
                catalog
                    .save_personal(
                        priced,
                        scope,
                        Some(base),
                        &["input_price".into(), "cached_price".into()],
                    )
                    .await?,
            )
        })
        .await?;
    let encoded = serde_json::to_value(&priced)?;
    assert_eq!(
        encoded
            .pointer("/text/input/pricing/configuration/fixed/token/rate/amount")
            .unwrap(),
        "1.25"
    );
    assert_eq!(
        encoded
            .pointer(
                "/text/input/pricing/configuration/fixed/token/cache/configuration/rate/amount"
            )
            .unwrap(),
        "0.25"
    );
    let configured =
        compallm_core::integrated::IntegratedModel::try_from((&priced, Protocol::Openai))?;
    personal
        .scope(async {
            Ok::<_, anyhow::Error>(
                catalog
                    .delete_personal("openai", "gpt-4o", scope, false)
                    .await?,
            )
        })
        .await?;
    assert_eq!(
        personal
            .scope(async {
                Ok::<_, anyhow::Error>(catalog.model("openai", "gpt-4o", Some(scope)).await?)
            })
            .await?
            .unwrap(),
        original
    );
    assert_eq!(configured.catalog().name, "private-name");
    Ok(())
}

#[path = "support/graphql.rs"]
mod graphql_support;

#[tokio::test]
#[ignore = "requires PERSONAL_CATALOG_TEST_URL with all migrations applied to an isolated database"]
async fn provider_graphql_creates_only_selected_models_and_keeps_personal_defaults_private()
-> anyhow::Result<()> {
    use compallm_core::{
        authentication::AccessToken, compression::DictionaryType,
        persistent::session::SessionRepository as _,
    };
    use sea_orm::{ColumnTrait, QueryFilter};
    let pool = Arc::new(Database::connect(std::env::var("PERSONAL_CATALOG_TEST_URL")?).await?);
    let root = DbContext::new(Arc::new(PostgresConnection::new(pool.clone())));
    DbContext::initialize_default(root.postgres().scoped())?;
    type Roles = <compallm_postgres::OrganizationRoleSchema as ModelTrait>::Entity;
    type RC = <Roles as EntityTrait>::Column;
    type Members = <compallm_postgres::OrganizationMemberSchema as ModelTrait>::Entity;
    type MC = <Members as EntityTrait>::Column;
    let role = Roles::find()
        .filter(RC::OrgOwner.eq(true))
        .one(pool.as_ref())
        .await?
        .unwrap();
    let identity = Members::find()
        .filter(MC::OrganizationId.eq(role.organization_id))
        .filter(MC::RoleId.eq(role.id))
        .one(pool.as_ref())
        .await?
        .unwrap();
    let organizations = compallm_postgres::repository::organization::OrganizationRepository;
    let (member, organization) = root
        .scope(
            organizations.find_membership(identity.organization_id as u64, identity.user_id as u64),
        )
        .await?
        .unwrap();
    compallm_postgres::init_id_generator("provider-graphql-integration")?;
    let mut session = Session::new(member.user_id, member.organization_id).await?;
    session.expires_at = compallm_utils::time::unix_timestamp() + 86400;
    root.scope(compallm_postgres::repository::session::SessionRepository.create(session.clone()))
        .await?;
    let dictionary =
        compallm_postgres::repository::dictionary::DictionaryRepository::new(root.clone())?;
    let dictionary = dictionary
        .latest(DictionaryType::AccessToken)
        .await?
        .unwrap();
    let test_name = format!("Provider GraphQL integration {}", session.id);
    let secret = "provider-flow-test-signing-secret-at-least-32-bytes";
    let token = AccessToken::User(UserAccessToken::new(
        session,
        PolicySnapshot::new(&member)?,
        Duration::from_secs(3600),
    )?)
    .compress(dictionary)
    .await?
    .encode(secret, Duration::from_secs(3600))?;
    let di = Box::leak(Box::new(compallm_api::di::Di::new(
        root,
        compallm_api::di::AuthSettings {
            jwt_secret: secret.into(),
            user_token_ttl_seconds: 3600,
            refresh_token_ttl_seconds: 86400,
        },
        compallm_api::di::GraphqlSettings {
            cookie_secure: false,
            public_origin: "http://localhost".into(),
            ..Default::default()
        },
        None,
    )));
    di.initialize_services()?;
    let router = graphql_support::browser_router(di);
    let execute = async |query: &str| graphql_support::execute(&router, &token, query).await;
    let global = execute(
        r#"{modelCatalog(providerCatalogId:"openai",id:"gpt-4o"){node{name origin inputPrice}}}"#,
    )
    .await?;
    assert!(global["errors"].is_null(), "{global}");
    let changed=execute(r#"mutation{modelCatalogCustomize(providerCatalogId:"openai",id:"gpt-4o",input:{name:"private-upstream"}){node{name origin}}}"#).await?;
    assert_eq!(
        changed["data"]["modelCatalogCustomize"]["node"]["origin"], "OVERRIDE",
        "{changed}"
    );
    let prices = execute(
        r#"mutation{modelCatalogCustomize(providerCatalogId:"openai",id:"gpt-4o",input:{
          inputPrice:{enabled:true,value:"1.25"},outputPrice:{enabled:true,value:"3.75"}
        }){node{name inputPrice outputPrice}}}"#,
    )
    .await?;
    let prices = &prices["data"]["modelCatalogCustomize"]["node"];
    assert_eq!(prices["name"], "private-upstream");
    assert_eq!(prices["inputPrice"], "1.25");
    assert_eq!(prices["outputPrice"], "3.75");

    let reset_price = execute(
        r#"mutation{modelCatalogCustomize(providerCatalogId:"openai",id:"gpt-4o",input:{
          inputPrice:{enabled:false}
        }){node{name inputPrice outputPrice}}}"#,
    )
    .await?;
    let reset_price = &reset_price["data"]["modelCatalogCustomize"]["node"];
    assert_eq!(
        reset_price["inputPrice"],
        global["data"]["modelCatalog"]["node"]["inputPrice"]
    );
    assert_eq!(reset_price["outputPrice"], "3.75");
    assert_eq!(reset_price["name"], "private-upstream");

    let public =
        execute(r#"{modelCatalog(providerCatalogId:"openai",id:"gpt-4o"){node{name}}}"#).await?;
    assert_eq!(
        public["data"]["modelCatalog"]["node"]["name"],
        global["data"]["modelCatalog"]["node"]["name"]
    );
    let search=execute(r#"{effectiveProviderCatalogs(search:"private-upstream",first:20){edges{node{id}} pageInfo{hasNextPage}}}"#).await?;
    assert!(search["errors"].is_null(), "{search}");
    assert_eq!(
        search["data"]["effectiveProviderCatalogs"]["edges"],
        serde_json::json!([])
    );
    let detail = execute(r#"{effectiveProviderCatalog(id:"openai"){node{models(filter:{name:{eq:"private-upstream"}}){edges{node{name}}}}}}"#).await?;
    assert_eq!(
        detail["data"]["effectiveProviderCatalog"]["node"]["models"]["edges"][0]["node"]["name"],
        "private-upstream",
        "{detail}"
    );
    for term in [
        "openai",
        "OPENAI",
        " openai ",
        "gpt-4o",
        "openai gpt-4o",
        "%",
        "_",
    ] {
        let searched = execute(&format!(
            "{{effectiveProviderCatalogs(search:{},first:100){{edges{{node{{id}}}}}}}}",
            serde_json::to_string(term)?
        ))
        .await?;
        assert!(searched["errors"].is_null(), "{term}: {searched}");
        let ids = searched["data"]["effectiveProviderCatalogs"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["node"]["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        if term.trim().eq_ignore_ascii_case("openai") {
            assert!(ids.contains(&"openai"), "{term}: {ids:?}");
        }
        if term == "%" || term.contains("gpt-4o") {
            assert!(
                ids.is_empty(),
                "unexpected provider matches for {term}: {ids:?}"
            );
        }
    }
    let added=execute(r#"mutation{modelCatalogCreate(providerCatalogId:"openai",input:{configuration:{name:"custom-upstream-text",protocol:OPENAI_CHAT_COMPLETIONS,path:"/chat/completions",limits:{context:128000},inputPrice:{enabled:true,value:"0.1"},outputPrice:{enabled:true,value:"0.2"},capabilities:[TEXT]}}){node{id origin inputPrice}}}"#).await?;
    assert_eq!(
        added["data"]["modelCatalogCreate"]["node"]["origin"], "CUSTOM",
        "{added}"
    );
    let custom_id = added["data"]["modelCatalogCreate"]["node"]["id"]
        .as_str()
        .unwrap();
    let deleted = execute(&format!(
        "mutation{{modelCatalogDelete(providerCatalogId:\"openai\",id:\"{custom_id}\"){{node}}}}"
    ))
    .await?;
    assert_eq!(
        deleted["data"]["modelCatalogDelete"]["node"], true,
        "{deleted}"
    );
    let create=execute(r#"mutation{integratedProviderCreate(input:{name:"Provider GraphQL integration",providerCatalogId:"openai",baseUrl:"https://api.openai.com/v1",apiKey:"test-only-provider-key",headers:[],models:[{id:"gpt-4o",protocol:OPENAI_CHAT_COMPLETIONS}]}){node{id name models{id catalog{name}}}}}"#.replace("Provider GraphQL integration",&test_name).as_str()).await?;
    assert!(create["errors"].is_null(), "{create}");
    let provider = &create["data"]["integratedProviderCreate"]["node"];
    assert_eq!(provider["models"].as_array().unwrap().len(), 1);
    assert_eq!(provider["models"][0]["catalog"]["name"], "private-upstream");
    let integration_id = provider["id"].as_str().unwrap();
    let model_id = provider["models"][0]["id"].as_str().unwrap();
    for enabled in [false, true] {
        let changed = execute(&format!(r#"mutation{{integratedModelSetEnabled(providerId:"{integration_id}",modelId:"{model_id}",enabled:{enabled}){{node}}}}"#)).await?;
        assert_eq!(
            changed["data"]["integratedModelSetEnabled"]["node"], true,
            "{changed}"
        );
        let detail = execute(&format!(
            r#"{{integratedProvider(id:"{integration_id}"){{node{{models{{id enabled}}}}}}}}"#
        ))
        .await?;
        let row = &detail["data"]["integratedProvider"]["node"]["models"][0];
        assert_eq!(row["id"], model_id, "{detail}");
        assert_eq!(row["enabled"], enabled);
    }
    let added_model = execute(&format!(r#"mutation{{integratedModelAdd(providerId:"{integration_id}",catalogKey:"gpt-4o-mini",protocol:OPENAI_CHAT_COMPLETIONS){{node{{enabled catalog{{catalogKey}}}}}}}}"#)).await?;
    assert_eq!(
        added_model["data"]["integratedModelAdd"]["node"]["catalog"]["catalogKey"], "gpt-4o-mini",
        "{added_model}"
    );
    let second_name = format!("{test_name} second");
    let second = execute(&format!(r#"mutation{{integratedProviderCreate(input:{{name:"{second_name}",providerCatalogId:"openai",baseUrl:"https://api.openai.com/v1",apiKey:"test-only-provider-key",headers:[],models:[{{id:"gpt-4o",protocol:OPENAI_CHAT_COMPLETIONS,configuration:{{name:"draft-override"}}}}]}}){{node{{id models{{catalog{{name}}}}}}}}}}"#)).await?;
    assert!(second["errors"].is_null(), "{second}");
    let second = &second["data"]["integratedProviderCreate"]["node"];
    let second_id = second["id"].as_str().unwrap();
    assert_eq!(second["models"][0]["catalog"]["name"], "draft-override");
    let edited = execute(&format!(r#"mutation{{integratedModelUpdate(providerId:"{integration_id}",id:"{model_id}",input:{{name:"installed-only"}}){{node{{id catalog{{name}}}}}}}}"#)).await?;
    assert!(edited["errors"].is_null(), "{edited}");
    assert_eq!(
        edited["data"]["integratedModelUpdate"]["node"]["id"],
        model_id
    );
    let update = execute(&format!(r#"mutation{{integratedProviderUpdate(id:"{integration_id}",input:{{baseUrl:"https://example.test/v1"}}){{node{{catalog{{baseUrl}}}}}}}}"#)).await?;
    assert!(update["errors"].is_null(), "{update}");
    let key = execute(&format!(r#"mutation{{integratedProviderReplaceKey(id:"{integration_id}",apiKey:"synthetic-replacement-key"){{node}}}}"#)).await?;
    assert_eq!(
        key["data"]["integratedProviderReplaceKey"]["node"], true,
        "{key}"
    );
    let second = execute(&format!(
        r#"{{integratedProvider(id:"{second_id}"){{node{{models{{catalog{{name}}}}}}}}}}"#
    ))
    .await?;
    assert_eq!(
        second["data"]["integratedProvider"]["node"]["models"][0]["catalog"]["name"],
        "draft-override"
    );
    let deleted = execute(&format!(
        r#"mutation{{integratedProviderDelete(id:"{second_id}"){{node}}}}"#
    ))
    .await?;
    assert_eq!(
        deleted["data"]["integratedProviderDelete"]["node"], true,
        "{deleted}"
    );
    assert!(
        execute(
            r#"mutation{modelCatalogReset(providerCatalogId:"openai",id:"gpt-4o"){node{origin}}}"#
        )
        .await?["errors"]
            .is_null()
    );
    let detail = execute(&format!(
        "{{integratedProvider(id:\"{}\"){{node{{models{{catalog{{name}}}}}}}}}}",
        provider["id"].as_str().unwrap()
    ))
    .await?;
    assert_eq!(
        detail["data"]["integratedProvider"]["node"]["models"][0]["catalog"]["name"],
        "installed-only"
    );
    if let Ok(path) = std::env::var("PROVIDER_BROWSER_FIXTURE") {
        std::fs::write(
            path,
            serde_json::to_vec(
                &serde_json::json!({"token":token,"organization":organization.name,"provider":provider["id"],"userId":member.user_id.to_string(),"organizationId":member.organization_id.to_string()}),
            )?,
        )?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires PERSONAL_CATALOG_TEST_URL with all migrations applied to an isolated database"]
async fn provider_chooser_searches_provider_fields_and_loads_models_on_detail() -> anyhow::Result<()>
{
    let pool = Arc::new(Database::connect(std::env::var("PERSONAL_CATALOG_TEST_URL")?).await?);
    let root = DbContext::new(Arc::new(PostgresConnection::new(pool)));
    root.scope(async {
        let catalog = CatalogRepository;
        for search in [None, Some("openai"), Some("together"), Some("opus")] {
            let providers = catalog
                .list(
                    Box::new(compallm_query::Query::default()),
                    compallm_query::Pagination {
                        first: Some(100),
                        ..Default::default()
                    },
                    vec![],
                    "chooser-test",
                    search,
                )
                .await?;
            if search.is_none() || search == Some("openai") {
                assert!(!providers.edges.is_empty());
            }
            if let Some(term) = search {
                assert!(providers.edges.iter().all(|edge| {
                    edge.node.id.to_lowercase().contains(term)
                        || edge.node.name.to_lowercase().contains(term)
                }));
            }
        }
        assert!(
            !catalog
                .models("openai", Box::new(compallm_query::Query::default()), None)
                .await?
                .is_empty()
        );
        assert!(
            catalog
                .models("bedrock", Box::new(compallm_query::Query::default()), None)
                .await?
                .iter()
                .all(|m| m.service_kind
                    == Some(compallm_core::catalog::configuration::ServiceKind::Llm))
        );
        assert!(
            catalog
                .models("ollama", Box::new(compallm_query::Query::default()), None)
                .await?
                .is_empty()
        );
        Ok::<_, anyhow::Error>(())
    })
    .await
}
