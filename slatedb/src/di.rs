use crate::{AdminService, DbService, SlateDbConfig};
use foyer::{
    BlockEngineConfig, DeviceBuilder, FileDeviceBuilder, HybridCacheBuilder, PsyncIoEngineConfig,
    RecoverMode,
};
use slatedb::Db;
use slatedb::admin::Admin;
use slatedb::db_cache::{CachedEntry, DbCache, foyer_hybrid::FoyerHybridCache};
use slatedb::object_store::aws::AmazonS3Builder;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

const DB_PATH: &str = "slatedb";
const MIN_DISK_CACHE_BYTES: usize = 256 * 1024;
const MAX_CACHE_BLOCK_BYTES: usize = 16 * 1024 * 1024;
const MEMORY_CACHE_BYTES: usize = 64 * 1024 * 1024;

pub struct Di {
    config: SlateDbConfig,
    db: Arc<Db>,
    admin: Admin,
    cache: Option<Arc<dyn DbCache>>,
}

impl Di {
    pub async fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let config = SlateDbConfig::from_env()?;
        let mut store = AmazonS3Builder::from_env()
            .with_bucket_name(&config.s3_bucket)
            .with_endpoint(config.s3_endpoint.to_string())
            .with_allow_http(config.s3_endpoint.scheme_str() == Some("http"));
        if let Some((access_key, secret_key)) = &config.s3_credentials {
            store = store
                .with_access_key_id(access_key)
                .with_secret_access_key(secret_key);
        }
        let store = Arc::new(store.build()?);
        let cache = disk_cache(&config).await?;
        let mut builder = Db::builder(DB_PATH, store.clone());
        if let Some(cache) = &cache {
            builder = builder.with_db_cache(cache.clone(), 0);
        }
        let db = Arc::new(builder.build().await?);
        let admin = Admin::builder(DB_PATH, store).build();
        Ok(Self {
            config,
            db,
            admin,
            cache,
        })
    }

    pub fn config(&self) -> &SlateDbConfig {
        &self.config
    }

    pub fn into_services(self) -> (DbService, AdminService) {
        let data = DbService::new(self.db);
        let mut admin = AdminService::new(data.clone(), self.admin);
        admin.cache = self.cache;
        (data, admin)
    }
}

async fn disk_cache(
    config: &SlateDbConfig,
) -> Result<Option<Arc<dyn DbCache>>, Box<dyn std::error::Error>> {
    let capacity = config.disk_storage_threshold;
    if capacity == 0 {
        return Ok(None);
    }
    if capacity < MIN_DISK_CACHE_BYTES {
        return Err("DISK_STORAGE_THREESOLD must be 0 or at least 262144 bytes".into());
    }

    let mut scope = DefaultHasher::new();
    (&config.s3_endpoint, &config.s3_bucket, DB_PATH).hash(&mut scope);
    std::fs::create_dir_all(&config.disk_cache_dir)?;
    let path = config
        .disk_cache_dir
        .join(format!("foyer-{:016x}.cache", scope.finish()));
    let device = FileDeviceBuilder::new(path)
        .with_capacity(capacity)
        .build()?;
    // Foyer needs at least four page-aligned blocks for flushing and reclamation.
    let block_size = MAX_CACHE_BLOCK_BYTES.min(capacity / 4);
    let block_size = block_size - block_size % 4096;
    let cache = HybridCacheBuilder::new()
        .with_name("slatedb")
        .with_flush_on_close(false)
        .memory(MEMORY_CACHE_BYTES)
        .with_weighter(|_, entry: &CachedEntry| entry.size())
        .storage()
        .with_io_engine_config(PsyncIoEngineConfig::new())
        .with_engine_config(BlockEngineConfig::new(device).with_block_size(block_size))
        .with_recover_mode(RecoverMode::None)
        .build()
        .await?;
    Ok(Some(Arc::new(FoyerHybridCache::new_with_cache(cache))))
}
