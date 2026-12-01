use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode},
    response::Response,
};

#[derive(Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FrontendSettings {
    pub port: u16,
    pub host: String,
    pub public_origin: String,
}

impl Default for FrontendSettings {
    fn default() -> Self {
        Self {
            port: 4186,
            host: "127.0.0.1".into(),
            public_origin: String::new(),
        }
    }
}

#[derive(Clone)]
struct Upstream {
    client: reqwest::Client,
    origin: String,
    public_origin: String,
}

pub struct Frontend {
    upstream: Upstream,
}

impl Frontend {
    pub fn new(settings: FrontendSettings) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        anyhow::ensure!(settings.port > 0, "Frontend port must be positive");
        let mut origin = reqwest::Url::parse("http://localhost")?;
        origin.set_host(Some(&settings.host))?;
        anyhow::ensure!(origin.host_str().is_some(), "Frontend host is required");
        origin
            .set_port(Some(settings.port))
            .map_err(|()| anyhow::anyhow!("Invalid frontend port"))?;
        if !settings.public_origin.is_empty() {
            let public = reqwest::Url::parse(&settings.public_origin)?;
            anyhow::ensure!(
                matches!(public.scheme(), "http" | "https")
                    && public.host_str().is_some()
                    && public.path() == "/",
                "Frontend public_origin must be an HTTP origin"
            );
        }
        Ok(Self {
            upstream: Upstream {
                client,
                origin: origin.origin().ascii_serialization(),
                public_origin: settings.public_origin,
            },
        })
    }

    pub fn router(&self) -> Router {
        Router::new()
            .fallback(proxy)
            .with_state(self.upstream.clone())
    }
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    let named = headers
        .get_all("connection")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().to_owned())
        .collect::<Vec<_>>();
    for name in named {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

async fn proxy(
    State(upstream): State<Upstream>,
    request: Request<Body>,
) -> Result<Response, StatusCode> {
    let (parts, body) = request.into_parts();
    let public_host = parts
        .headers
        .get("host")
        .cloned()
        .ok_or(StatusCode::BAD_REQUEST)?;
    let mut headers = parts.headers;
    strip_hop_headers(&mut headers);
    for name in [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "x-real-ip",
    ] {
        headers.remove(name);
    }
    let public = if upstream.public_origin.is_empty() {
        None
    } else {
        reqwest::Url::parse(&upstream.public_origin).ok()
    };
    let host = public.as_ref().map(|url| match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    });
    headers.insert(
        "x-forwarded-host",
        match host {
            Some(host) => host
                .parse()
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
            None => public_host,
        },
    );
    headers.insert(
        "x-forwarded-proto",
        public
            .as_ref()
            .map_or("http", |url| url.scheme())
            .parse()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
    let target = format!(
        "{}{}",
        upstream.origin,
        parts.uri.path_and_query().map_or("/", |v| v.as_str())
    );
    use hero::cancellation::{CancellationToken, FutureExtension};
    let deadline = CancellationToken::timeout(std::time::Duration::from_secs(45));
    let response = upstream
        .client
        .request(parts.method, target)
        .headers(headers)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .with_cancel(&deadline)
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|error| {
            tracing::warn!(%error, "Portal upstream unavailable");
            StatusCode::BAD_GATEWAY
        })?;
    let status = response.status();
    let mut headers = response.headers().clone();
    strip_hop_headers(&mut headers);
    let mut outgoing = Response::new(Body::from_stream(response.bytes_stream()));
    *outgoing.status_mut() = status;
    *outgoing.headers_mut() = headers;
    Ok(outgoing)
}
