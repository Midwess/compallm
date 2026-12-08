use super::protocol::RequestProtocol;
use crate::Connection;
use http::{HeaderMap, Method, header::AUTHORIZATION};
use sec::{Mut, Read};
use std::io;

#[derive(Default)]
pub(in crate::router) struct CredentialHeaderValid(pub(in crate::router) bool);

const ANTHROPIC_API_KEY: &str = "x-api-key";
const GEMINI_API_KEY: &str = "x-goog-api-key";

pub(in crate::router) async fn authorization(
    connection: Read<'_, Connection>,
    protocol: Read<'_, Option<RequestProtocol>>,
    mut valid: Mut<'_, CredentialHeaderValid>,
) -> io::Result<()> {
    let headers = connection.headers();
    valid.0 = connection.method() == Method::POST
        && !has_competing_credentials(headers)
        && match *protocol {
            Some(RequestProtocol::ChatCompletions) => {
                authorize_openai_compatible_chat_completions(headers)
            }
            Some(RequestProtocol::Responses) => authorize_openai_responses(headers),
            Some(RequestProtocol::Messages) => authorize_anthropic_messages(headers),
            Some(RequestProtocol::Gemini) => authorize_google_gemini(headers),
            Some(RequestProtocol::OllamaChat) => authorize_ollama_chat(headers),
            None => false,
        };
    Ok(())
}

fn authorize_openai_compatible_chat_completions(headers: &HeaderMap) -> bool {
    has_valid_bearer_header(headers)
}

fn authorize_openai_responses(headers: &HeaderMap) -> bool {
    has_valid_bearer_header(headers)
}

fn authorize_anthropic_messages(headers: &HeaderMap) -> bool {
    has_valid_api_key_header(headers, ANTHROPIC_API_KEY) || has_valid_bearer_header(headers)
}

fn authorize_google_gemini(headers: &HeaderMap) -> bool {
    has_valid_api_key_header(headers, GEMINI_API_KEY) || has_valid_bearer_header(headers)
}

fn authorize_ollama_chat(headers: &HeaderMap) -> bool {
    has_valid_bearer_header(headers)
}

fn has_competing_credentials(headers: &HeaderMap) -> bool {
    [AUTHORIZATION.as_str(), ANTHROPIC_API_KEY, GEMINI_API_KEY]
        .into_iter()
        .flat_map(|name| headers.get_all(name))
        .nth(1)
        .is_some()
}

fn has_valid_api_key_header(headers: &HeaderMap, name: &'static str) -> bool {
    headers.get(name).is_some_and(|value| {
        let key = value.as_bytes();
        !key.is_empty()
            && key
                .iter()
                .all(|byte| byte.is_ascii_graphic() && *byte != b',')
    })
}

fn has_valid_bearer_header(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };

    let mut parts = value.split_ascii_whitespace();
    let (Some(scheme), Some(token), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let token = token.trim_end_matches('=');
    scheme.eq_ignore_ascii_case("Bearer")
        && !token.is_empty()
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
}
