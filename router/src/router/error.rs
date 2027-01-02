use super::handler::response_string::ResponseString;
use codec::{
    decoder::DecoderError, encoder::EncoderError,
    llm::text::protocol::copenai::request::RequestEncodeError,
};
use std::sync::Arc;
use std::{error::Error, io};

#[derive(Debug, thiserror::Error)]
pub enum RouterError {
    #[error("could not build the router schedule")]
    Schedule(#[source] io::Error),
    #[error("router orchestration failed")]
    Orchestration(#[from] io::Error),
    #[error("API key identity is outside the supported range")]
    InvalidKeyIdentity(#[source] std::num::TryFromIntError),
    #[error("invalid router state: {0}")]
    State(&'static str),
    #[error("could not read the client request")]
    ClientRead(#[source] io::Error),
    #[error("could not write to the client")]
    ClientWrite(#[source] io::Error),
    #[error("could not encode the request rejection")]
    RejectionEncode(#[source] serde_json::Error),
    #[error("could not deliver the request rejection")]
    RejectionWrite(#[source] io::Error),
    #[error("could not retain the client request")]
    RetentionWrite(#[source] io::Error),
    #[error("could not read the retained client request")]
    RetentionRead(#[source] io::Error),
    #[error("could not decode the client request")]
    RequestDecode(#[source] DecoderError),
    #[error("could not encode the upstream request")]
    RequestEncode(#[source] RequestEncodeError),
    #[error("encoded request exceeds the output limit")]
    RequestTooLarge,
    #[error("router database operation failed")]
    Database(#[source] sea_orm::DbErr),
    #[error("router database operation failed")]
    BatchRead(#[source] Arc<sea_orm::DbErr>),
    #[error("could not generate a usage ID")]
    UsageId(#[source] compallm_postgres::DistributedIdError),
    #[error("the usage log is full or closed")]
    UsageLogUnavailable,
    #[error("all eligible routes for the requested model are temporarily unavailable")]
    RoutesUnavailable,
    #[error("no eligible route for the requested model")]
    RouteNotFound,
    #[error("invalid upstream configuration: {0}")]
    ProviderConfiguration(&'static str),
    #[error("unsupported router operation: {0}")]
    Unsupported(&'static str),
    #[error("could not connect to the upstream provider")]
    UpstreamConnect(#[source] io::Error),
    #[error("upstream connection deadline expired")]
    UpstreamConnectTimeout,
    #[error("could not configure upstream TLS")]
    UpstreamTlsConfig(#[source] tokio_rustls::rustls::Error),
    #[error("upstream TLS handshake failed")]
    UpstreamTls(#[source] io::Error),
    #[error("could not write the upstream HTTP headers")]
    UpstreamRequestHeaders(#[source] reqwless::Error),
    #[error("could not write the upstream request body")]
    UpstreamWrite(#[source] io::Error),
    #[error("upstream request deadline expired")]
    UpstreamTimeout,
    #[error("could not read the upstream HTTP headers")]
    UpstreamResponseHeaders(#[source] reqwless::Error),
    #[error("could not read the upstream response body")]
    UpstreamBody(#[source] reqwless::Error),
    #[error("upstream provider returned HTTP {0}")]
    UpstreamStatus(u16),
    #[error("invalid upstream response: {0}")]
    InvalidUpstreamResponse(&'static str),
    #[error("could not decode the upstream response")]
    ResponseDecode(#[source] Box<dyn Error + Send + Sync>),
    #[error("could not encode the client response")]
    ResponseEncode(#[source] EncoderError),
}

impl RouterError {
    pub(super) fn failed_before_upstream_status(&self) -> bool {
        matches!(
            self,
            Self::UpstreamConnect(_)
                | Self::UpstreamConnectTimeout
                | Self::UpstreamTls(_)
                | Self::UpstreamRequestHeaders(_)
                | Self::UpstreamWrite(_)
                | Self::UpstreamTimeout
        )
    }

    pub(super) fn is_retryable_request(&self) -> bool {
        matches!(
            self,
            Self::UpstreamConnect(_)
                | Self::UpstreamConnectTimeout
                | Self::UpstreamTls(_)
                | Self::UpstreamStatus(429 | 503)
        )
    }

    pub(super) fn response(&self) -> ResponseString {
        match self {
            Self::RequestDecode(_) | Self::RequestEncode(_) => ResponseString::BadRequest,
            Self::UpstreamStatus(400 | 422) => ResponseString::BadRequest,
            Self::RequestTooLarge | Self::UpstreamStatus(413) => ResponseString::PayloadTooLarge,
            Self::RouteNotFound => ResponseString::NotFound,
            Self::Database(_)
            | Self::BatchRead(_)
            | Self::RoutesUnavailable
            | Self::ProviderConfiguration(_)
            | Self::RetentionRead(_)
            | Self::RetentionWrite(_)
            | Self::State(_) => ResponseString::ServiceUnavailable,
            Self::Unsupported(_) | Self::ResponseEncode(EncoderError::Unsupported(_)) => {
                ResponseString::NotImplemented
            }
            Self::UpstreamTimeout | Self::UpstreamConnectTimeout => ResponseString::GatewayTimeout,
            _ => ResponseString::BadGateway,
        }
    }
}
