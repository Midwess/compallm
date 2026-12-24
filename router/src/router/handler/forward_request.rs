use super::{
    decode_request::{RequestDecode, RequestRejection},
    encode_request::encode_selected_request,
    protocol::RequestProtocol,
    select_provider::{ProviderTarget, SelectedProvider},
};
use crate::{Connection, connection::ChunkBuffer, router::RouterError};
use compallm_core::{
    catalog::configuration::{ApiKeyAuthentication, Authentication, EndpointMode, Protocol},
    integrated::ProviderCredentialCipher,
};
use compallm_postgres::repository::route_health::RouteHealth;
use embedded_io_adapters::tokio_1::FromTokio;
use embedded_io_async::Write;
use hero::cancellation::{CancellationToken, FutureExtension};
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwless::request::{Request, RequestBuilder};
use sea_orm::DatabaseConnection;
use sec::{Mut, Read, Res};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};
use url::{Position, Url};

#[derive(Clone)]
pub(in crate::router) struct Upstream {
    tls: TlsConnector,
    cipher: Option<&'static ProviderCredentialCipher>,
}

impl Upstream {
    pub(in crate::router) fn new(
        cipher: Option<&'static ProviderCredentialCipher>,
    ) -> Result<Self, RouterError> {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(RouterError::UpstreamTlsConfig)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            tls: TlsConnector::from(Arc::new(config)),
            cipher,
        })
    }
}

pub(in crate::router) struct UpstreamResponse {
    pub(super) gemini_stream: bool,
    pub(super) socket: UpstreamSocket,
    pub(super) deadline: CancellationToken,
    pub(super) health: RouteHealth,
}

pub(super) type UpstreamSocket = FromTokio<Box<dyn Socket>>;

pub(super) trait Socket: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Socket for T {}

struct ProviderRequest {
    url: Url,
    headers: HeaderMap,
    timeout: Duration,
}

pub(in crate::router) async fn forward_request(
    upstream: Res<'_, Upstream>,
    database: Res<'_, DatabaseConnection>,
    mut connection: Mut<'_, Connection>,
    selected: Read<'_, Result<SelectedProvider, RouterError>>,
    decoded: Read<'_, RequestDecode>,
    protocol: Read<'_, Option<RequestProtocol>>,
    mut output: Mut<'_, ChunkBuffer>,
    mut upstream_response: Mut<'_, Option<UpstreamResponse>>,
    mut rejection: Mut<'_, Option<RequestRejection>>,
) -> Result<(), RouterError> {
    let selected = match &*selected {
        Ok(selected) => selected,
        Err(error) => {
            *rejection = Some(RequestRejection::Response(error.response()));
            return Ok(());
        }
    };
    let RequestDecode::Decoded { body, .. } = *decoded else {
        return Err(RouterError::State("request body missing"));
    };
    let protocol = protocol
        .as_ref()
        .ok_or(RouterError::State("request protocol missing"))?;
    let request = match provider_request(&upstream, &selected.target) {
        Ok(request) => request,
        Err(error) => {
            *rejection = Some(RequestRejection::Response(error.response()));
            return Ok(());
        }
    };
    let health = selected.target.health;
    let timeout = if health.is_probe() {
        request.timeout.min(Duration::from_secs(30))
    } else {
        request.timeout
    };
    let deadline = CancellationToken::current_or_new().child_timeout(timeout);
    let result = async {
        let encoder = selected.request_encoder()?;
        let mut socket = connect(&upstream, &request).await?;
        encode_selected_request(
            &mut connection,
            body,
            protocol,
            selected,
            encoder,
            &mut output,
            &mut socket,
        )
        .await?;
        socket
            .write_all(b"0\r\n\r\n")
            .await
            .map_err(RouterError::UpstreamWrite)?;
        socket.flush().await.map_err(RouterError::UpstreamWrite)?;
        Ok(socket)
    }
    .with_cancel(&deadline)
    .await
    .unwrap_or(Err(RouterError::UpstreamTimeout));
    match result {
        Ok(socket) => {
            *upstream_response = Some(UpstreamResponse {
                gemini_stream: request.url.path().ends_with(":streamGenerateContent"),
                socket,
                deadline,
                health,
            })
        }
        Err(RouterError::RequestDecode(_) | RouterError::RequestEncode(_)) => {
            *rejection = Some(RequestRejection::BadRequest(
                "The request could not be encoded for the selected provider.",
            ))
        }
        Err(error @ RouterError::UpstreamConnect(_)) => return Err(error),
        Err(
            error @ (RouterError::UpstreamTls(_)
            | RouterError::UpstreamRequestHeaders(_)
            | RouterError::UpstreamWrite(_)
            | RouterError::UpstreamTimeout),
        ) => {
            if health.is_probe() && health.record_failure(&database).await.is_err() {
                tracing::warn!("Could not record upstream probe failure");
            }
            *rejection = Some(RequestRejection::Response(error.response()));
        }
        Err(error) => *rejection = Some(RequestRejection::Response(error.response())),
    }
    Ok(())
}

async fn connect(
    upstream: &Upstream,
    config: &ProviderRequest,
) -> Result<UpstreamSocket, RouterError> {
    let host = config
        .url
        .host_str()
        .ok_or(RouterError::InvalidUpstreamResponse(
            "upstream host missing",
        ))?;
    let hostname = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let port = config
        .url
        .port_or_known_default()
        .ok_or(RouterError::InvalidUpstreamResponse(
            "upstream port missing",
        ))?;
    let socket = TcpStream::connect((hostname, port))
        .await
        .map_err(RouterError::UpstreamConnect)?;
    socket
        .set_nodelay(true)
        .map_err(RouterError::UpstreamConnect)?;
    let socket: Box<dyn Socket> = if config.url.scheme() == "https" {
        let server_name = ServerName::try_from(hostname.to_owned())
            .map_err(|_| RouterError::InvalidUpstreamResponse("invalid TLS server name"))?;
        Box::new(
            upstream
                .tls
                .connect(server_name, socket)
                .await
                .map_err(RouterError::UpstreamTls)?,
        )
    } else {
        Box::new(socket)
    };
    let mut socket = FromTokio::new(socket);
    let mut headers = Vec::with_capacity(config.headers.len() + 1);
    for (name, value) in &config.headers {
        let value = std::str::from_utf8(value.as_bytes())
            .map_err(|_| RouterError::ProviderConfiguration("invalid HTTP header"))?;
        headers.push((name.as_str(), value));
    }
    headers.push(("Connection", "close"));
    Request::post(&config.url[Position::BeforePath..])
        .host(&config.url[Position::BeforeHost..Position::AfterPort])
        .headers(&headers)
        .body(())
        .build()
        .write_header(&mut socket)
        .await
        .map_err(RouterError::UpstreamRequestHeaders)?;
    Ok(socket)
}

fn provider_request(
    upstream: &Upstream,
    target: &ProviderTarget,
) -> Result<ProviderRequest, RouterError> {
    let connection = &target.connection;
    let unavailable = || RouterError::ProviderConfiguration("invalid provider connection settings");
    if connection.endpoint.mode != EndpointMode::Fixed {
        return Err(RouterError::Unsupported(
            "provider endpoint or authentication",
        ));
    }
    let mut url = Url::parse(connection.base_url.as_deref().ok_or_else(unavailable)?)
        .map_err(|_| unavailable())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(unavailable());
    }
    let path = connection.path.as_deref().ok_or_else(unavailable)?;
    if !path.starts_with('/') || path.contains(['{', '}', '?', '#']) {
        return Err(RouterError::Unsupported(
            "provider endpoint or authentication",
        ));
    }
    url.set_path(&format!("{}{path}", url.path().trim_end_matches('/')));

    let mut headers = header::HeaderMap::new();
    for (name, value) in target.provider_headers.iter().chain(&target.model_headers) {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| unavailable())?;
        if matches!(
            name,
            header::HOST
                | header::CONTENT_LENGTH
                | header::TRANSFER_ENCODING
                | header::CONNECTION
                | header::CONTENT_ENCODING
                | header::EXPECT
        ) {
            return Err(unavailable());
        }
        headers.insert(
            name,
            HeaderValue::from_str(value).map_err(|_| unavailable())?,
        );
    }
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if target.protocol == Protocol::Anthropic {
        headers
            .entry(HeaderName::from_static("anthropic-version"))
            .or_insert(HeaderValue::from_static("2023-06-01"));
    }
    let mut query = connection.query.clone();
    if target.protocol == Protocol::Gemini && path.ends_with(":streamGenerateContent") {
        query.insert("alt".into(), "sse".into());
    }
    match connection
        .authentication
        .as_ref()
        .or(target.provider_connection.authentication.as_ref())
    {
        Some(Authentication::None) => {}
        Some(Authentication::ApiKey(config)) => {
            let cipher = upstream.cipher.ok_or_else(unavailable)?;
            let secret = target
                .credential
                .as_ref()
                .ok_or_else(unavailable)?
                .read(cipher)
                .map_err(|_| unavailable())?;
            match config.placement.as_ref().ok_or_else(unavailable)? {
                ApiKeyAuthentication::Header { api_key_header } => {
                    let name = HeaderName::from_bytes(api_key_header.name.as_bytes())
                        .map_err(|_| unavailable())?;
                    if matches!(
                        name,
                        header::HOST
                            | header::CONTENT_LENGTH
                            | header::TRANSFER_ENCODING
                            | header::CONNECTION
                            | header::CONTENT_ENCODING
                            | header::EXPECT
                            | header::CONTENT_TYPE
                    ) {
                        return Err(unavailable());
                    }
                    let mut value =
                        HeaderValue::from_str(&format!("{}{secret}", api_key_header.prefix))
                            .map_err(|_| unavailable())?;
                    value.set_sensitive(true);
                    headers.insert(name, value);
                }
                ApiKeyAuthentication::Query { api_key_query } => {
                    query.insert(api_key_query.clone(), secret);
                }
            }
        }
        _ => {
            return Err(RouterError::Unsupported(
                "provider endpoint or authentication",
            ));
        }
    }
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    let timeout = Duration::from_millis(u64::from(
        connection
            .timeout_ms
            .or(target.provider_connection.timeout_ms)
            .unwrap_or(30_000),
    ));
    Ok(ProviderRequest {
        url,
        headers,
        timeout,
    })
}
