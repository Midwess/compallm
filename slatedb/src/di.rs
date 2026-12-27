use crate::{AdminService, DbService, SlateDbConfig};
use slatedb::Db;
use slatedb::admin::Admin;
use slatedb::object_store::aws::AmazonS3Builder;
use std::sync::Arc;

const DB_PATH: &str = "slatedb";

pub struct Di {
    config: SlateDbConfig,
    db: Arc<Db>,
    admin: Admin,
}

impl Di {
    pub async fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let config = SlateDbConfig::from_env()?;
        let store = Arc::new(
            AmazonS3Builder::from_env()
                .with_bucket_name(&config.s3_bucket)
                .with_endpoint(config.s3_endpoint.to_string())
                .with_allow_http(config.s3_endpoint.scheme_str() == Some("http"))
                .build()?,
        );
        let db = Arc::new(Db::open(DB_PATH, store.clone()).await?);
        let admin = Admin::builder(DB_PATH, store).build();
        Ok(Self { config, db, admin })
    }

    pub fn config(&self) -> &SlateDbConfig {
        &self.config
    }

    pub fn into_services(self) -> (DbService, AdminService) {
        let data = DbService::new(self.db);
        let admin = AdminService::new(data.clone(), self.admin);
        (data, admin)
    }
}
