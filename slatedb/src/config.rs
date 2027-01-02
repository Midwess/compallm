use crate::PasswordAuth;
use http::Uri;
use std::env::{self, VarError};
use std::num::NonZeroU16;
use std::path::PathBuf;

pub struct SlateDbConfig {
    pub disk_storage_threshold: usize,
    pub disk_cache_dir: PathBuf,
    pub s3_endpoint: Uri,
    pub s3_bucket: String,
    pub s3_credentials: Option<(String, String)>,
    pub grpc_port: NonZeroU16,
    pub auth: PasswordAuth,
    pub vanguard_admin_url: String,
    pub vanguard_replica_id: String,
    pub vanguard_replica_url: Option<String>,
}

impl SlateDbConfig {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let password =
            env::var("SLATEDB_PASSWORD").map_err(|error| format!("SLATEDB_PASSWORD: {error}"))?;
        let auth = PasswordAuth::new(&password)?;
        let value = env::var("DISK_STORAGE_THREESOLD")
            .map_err(|error| format!("DISK_STORAGE_THREESOLD: {error}"))?;
        let disk_storage_threshold = value
            .parse()
            .map_err(|error| format!("DISK_STORAGE_THREESOLD: {error}"))?;
        let disk_cache_dir = env::var_os("DISK_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".dev/slatedb-cache"));
        let s3_endpoint = match env::var("S3_ENDPOINT") {
            Ok(value) => value
                .parse::<Uri>()
                .map_err(|error| format!("S3_ENDPOINT: {error}"))?,
            Err(VarError::NotPresent) => Uri::from_static("http://127.0.0.1:9000"),
            Err(error) => return Err(format!("S3_ENDPOINT: {error}").into()),
        };
        if !matches!(s3_endpoint.scheme_str(), Some("http" | "https"))
            || s3_endpoint.host().is_none()
        {
            return Err("S3_ENDPOINT must be an absolute HTTP or HTTPS URL".into());
        }
        let s3_bucket = match env::var("S3_BUCKET") {
            Ok(value) => value,
            Err(VarError::NotPresent) => "compallm".into(),
            Err(error) => return Err(format!("S3_BUCKET: {error}").into()),
        };
        if s3_bucket.trim().is_empty() {
            return Err("S3_BUCKET must not be empty".into());
        }
        let s3_credentials = match (env_or("S3_ACCESS_KEY", "")?, env_or("S3_SECRET_KEY", "")?) {
            (access, secret) if access.is_empty() && secret.is_empty() => None,
            (access, secret) if !access.is_empty() && !secret.is_empty() => Some((access, secret)),
            _ => return Err("S3_ACCESS_KEY and S3_SECRET_KEY must be set together".into()),
        };
        let grpc_port = match env::var("PORT") {
            Ok(value) => value,
            Err(VarError::NotPresent) => "50051".into(),
            Err(error) => return Err(format!("PORT: {error}").into()),
        }
        .parse()
        .map_err(|_| "PORT must be an integer from 1 to 65535")?;
        Ok(Self {
            disk_storage_threshold,
            disk_cache_dir,
            s3_endpoint,
            s3_bucket,
            s3_credentials,
            grpc_port,
            auth,
            vanguard_admin_url: env_or("VANGUARD_ADMIN_URL", "http://127.0.0.1:8081")?,
            vanguard_replica_id: env_or("SLATEDB_VANGUARD_REPLICA_ID", "compallm-slatedb")?,
            vanguard_replica_url: match env_or("SLATEDB_VANGUARD_REPLICA_URL", "")? {
                url if url.is_empty() => None,
                url => Some(url),
            },
        })
    }
}

fn env_or(name: &str, default: &str) -> Result<String, String> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(VarError::NotPresent) => Ok(default.into()),
        Err(error) => Err(format!("{name}: {error}")),
    }
}
