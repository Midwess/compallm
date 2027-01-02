use super::{
    decode_request::RequestDecode,
    encode_request::encode_selected_request,
    protocol::RequestProtocol,
    request_scan::{NativeBody, StreamUsage},
    select_provider::{ProviderTarget, SelectedProvider},
};
use crate::{
    Connection,
    connection::{ChunkBuffer, ChunkTarget, ChunkWriter},
    router::RouterError,
};
use codec::llm::text::response::native::NativeProtocol;
use compallm_core::{
    catalog::configuration::{ApiKeyAuthentication, Authentication, EndpointMode, Protocol},
    integrated::ProviderCredentialCipher,
};
use embedded_io_adapters::tokio_1::FromTokio;
use embedded_io_async::Write;
use hero::cancellation::{CancellationToken, FutureExtension};
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwless::request::{Request, RequestBuilder};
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

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const USAGE_MEMBER: &str = r#""include_usage":true"#;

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
}

pub(super) type UpstreamSocket = FromTokio<Box<dyn Socket>>;

pub(super) trait Socket: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Socket for T {}

impl ChunkTarget for UpstreamSocket {
    type Error = RouterError;

    async fn write_frame(&mut self, frame: &[u8]) -> Result<(), RouterError> {
        self.write_all(frame)
            .await
            .map_err(RouterError::UpstreamWrite)
    }
}

struct ProviderRequest {
    url: Url,
    headers: HeaderMap,
    timeout: Duration,
}

pub(in crate::router) async fn forward_request(
    upstream: Res<'_, Upstream>,
    mut connection: Mut<'_, Connection>,
    selected: Read<'_, Result<SelectedProvider, RouterError>>,
    decoded: Read<'_, RequestDecode>,
    protocol: Read<'_, Option<RequestProtocol>>,
    mut output: Mut<'_, ChunkBuffer>,
    mut upstream_response: Mut<'_, Option<UpstreamResponse>>,
) -> Result<(), RouterError> {
    let selected = selected
        .as_ref()
        .map_err(|_| RouterError::State("provider not selected"))?;
    let RequestDecode::Decoded { body, stream, .. } = *decoded else {
        return Err(RouterError::State("request body missing"));
    };
    let protocol = protocol
        .as_ref()
        .ok_or(RouterError::State("request protocol missing"))?;
    let mut request = provider_request(&upstream, &selected.target)?;
    let native = protocol.native_to(selected.target.protocol);
    if native == Some(NativeProtocol::Messages) {
        forward_beta_features(connection.headers(), &mut request.headers);
    }
    let translation = match native {
        Some(_) => None,
        None => Some(selected.request_encoder()?),
    };
    let scope = CancellationToken::current_or_new();
    let connect_timeout = selected.probe.as_ref().map_or(CONNECT_TIMEOUT, |probe| {
        CONNECT_TIMEOUT.min(probe.remaining())
    });
    if connect_timeout.is_zero() {
        return Err(RouterError::UpstreamConnectTimeout);
    }
    let connect_deadline = scope.child_timeout(connect_timeout);
    let mut socket = connect(&upstream, &request)
        .with_cancel(&connect_deadline)
        .await
        .unwrap_or(Err(RouterError::UpstreamConnectTimeout))?;
    drop(connect_deadline);
    let deadline = scope.child_timeout(request.timeout);
    let probe_deadline = selected
        .probe
        .as_ref()
        .map(|probe| deadline.child_timeout(probe.remaining()));
    let upload_deadline = probe_deadline.as_ref().unwrap_or(&deadline);
    async {
        write_request_headers(&mut socket, &request).await?;
        connection
            .flush_retention()
            .await
            .map_err(RouterError::RetentionWrite)?;
        match translation {
            Some(encoder) => {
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
            }
            None => {
                let (length, native_body) = body.native();
                // The router removes this usage again for clients that did not request it.
                let request_stream_usage =
                    stream && matches!(protocol, RequestProtocol::ChatCompletions);
                forward_native_body(
                    &mut connection,
                    length,
                    native_body,
                    request_stream_usage,
                    &selected.target.model,
                    &mut output,
                    &mut socket,
                )
                .await?;
            }
        }
        socket
            .write_all(b"0\r\n\r\n")
            .await
            .map_err(RouterError::UpstreamWrite)?;
        socket.flush().await.map_err(RouterError::UpstreamWrite)?;
        Ok(())
    }
    .with_cancel(upload_deadline)
    .await
    .unwrap_or(Err(RouterError::UpstreamTimeout))?;
    *upstream_response = Some(UpstreamResponse {
        gemini_stream: request.url.path().ends_with(":streamGenerateContent"),
        socket,
        deadline,
    });
    Ok(())
}

/// Forwards a body whose protocol the provider shares, replacing only what the route requires.
async fn forward_native_body(
    connection: &mut Connection,
    length: usize,
    body: &NativeBody,
    request_stream_usage: bool,
    upstream_model: &str,
    buffer: &mut ChunkBuffer,
    target: &mut UpstreamSocket,
) -> Result<(), RouterError> {
    let model = body
        .model
        .map(|(start, end)| {
            serde_json::to_string(upstream_model)
                .map(|model| (start, end, model))
                .map_err(|_| RouterError::State("upstream model is not valid JSON text"))
        })
        .transpose()?;
    let usage = request_stream_usage
        .then(|| match body.stream_usage {
            StreamUsage::Absent => Some((
                body.start,
                body.start,
                format!(r#""stream_options":{{{USAGE_MEMBER}}},"#),
            )),
            StreamUsage::Null { start, end } => Some((start, end, format!("{{{USAGE_MEMBER}}}"))),
            StreamUsage::Options { start, empty } => {
                let separator = if empty { "" } else { "," };
                Some((start, start, format!("{USAGE_MEMBER}{separator}")))
            }
            StreamUsage::Value { start, end } => Some((start, end, "true".into())),
            StreamUsage::Keep => None,
        })
        .flatten();
    let mut edits = [model, usage];
    edits.sort_unstable_by_key(|edit| edit.as_ref().map(|(start, ..)| *start));
    let mut writer = ChunkWriter::new(buffer);
    let mut position = 0;
    for (start, end, replacement) in edits.iter().flatten() {
        copy_retained(connection, position, *start, &mut writer, target).await?;
        writer.write(replacement.as_bytes(), target).await?;
        position = *end;
    }
    copy_retained(connection, position, length, &mut writer, target).await?;
    writer.flush(target).await
}

async fn copy_retained(
    connection: &mut Connection,
    mut offset: usize,
    end: usize,
    writer: &mut ChunkWriter<'_>,
    target: &mut UpstreamSocket,
) -> Result<(), RouterError> {
    while offset < end {
        let bytes = connection
            .read_retained(offset, end - offset)
            .await
            .map_err(RouterError::RetentionRead)?;
        if bytes.is_empty() {
            return Err(RouterError::State("retained request is incomplete"));
        }
        offset += bytes.len();
        writer.write(bytes, target).await?;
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
    Ok(FromTokio::new(socket))
}

async fn write_request_headers(
    socket: &mut UpstreamSocket,
    config: &ProviderRequest,
) -> Result<(), RouterError> {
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
        .write_header(socket)
        .await
        .map_err(RouterError::UpstreamRequestHeaders)
}

/// Keeps the beta features the client body relies on, next to those of the route.
fn forward_beta_features(client: &HeaderMap, provider: &mut HeaderMap) {
    const ANTHROPIC_BETA: HeaderName = HeaderName::from_static("anthropic-beta");
    for value in client.get_all(ANTHROPIC_BETA) {
        provider.append(ANTHROPIC_BETA, value.clone());
    }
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
