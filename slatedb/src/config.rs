use http::Uri;
use std::env::{self, VarError};
use std::num::NonZeroU16;

pub struct SlateDbConfig {
    pub disk_storage_threshold: u64,
    pub s3_endpoint: Uri,
    pub s3_bucket: String,
    pub grpc_port: NonZeroU16,
}

impl SlateDbConfig {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let value = env::var("DISK_STORAGE_THREESOLD")
            .map_err(|error| format!("DISK_STORAGE_THREESOLD: {error}"))?;
        let disk_storage_threshold = value
            .parse()
            .map_err(|error| format!("DISK_STORAGE_THREESOLD: {error}"))?;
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
        let grpc_port = match env::var("PORT") {
            Ok(value) => value,
            Err(VarError::NotPresent) => "50051".into(),
            Err(error) => return Err(format!("PORT: {error}").into()),
        }
        .parse()
        .map_err(|_| "PORT must be an integer from 1 to 65535")?;
        Ok(Self {
            disk_storage_threshold,
            s3_endpoint,
            s3_bucket,
            grpc_port,
        })
    }
}
