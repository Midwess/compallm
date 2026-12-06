use crate::Connection;
use codec::{
    json::JsonDecoder,
    llm::text::protocol::{
        anthropic::request::AnthropicRequestDecoder,
        copenai::request::CompatibleOpenAIRequestDecoder, gemini::request::GeminiRequestDecoder,
        ollama::request::OllamaRequestDecoder,
        openai_response::request::OpenAIResponseRequestDecoder,
    },
};
use http::{Method, Uri};
use sec::Mut;
use std::io;

pub enum RequestDecoder<'path> {
    ChatCompletions(CompatibleOpenAIRequestDecoder),
    Responses(OpenAIResponseRequestDecoder),
    Messages(AnthropicRequestDecoder),
    Gemini(GeminiRequestDecoder<'path>),
    OllamaChat(OllamaRequestDecoder),
}

enum Endpoint<'path> {
    ChatCompletions,
    Responses,
    Messages,
    Gemini(&'path str),
    OllamaChat,
}

impl<'path> Endpoint<'path> {
    fn from_path(path: &'path str) -> Option<Self> {
        let path = path.split_once('?').map_or(path, |(path, _)| path);
        Some(match path {
            "/v1/chat/completions" => Self::ChatCompletions,
            "/v1/responses" => Self::Responses,
            "/v1/messages" => Self::Messages,
            "/api/chat" => Self::OllamaChat,
            _ => {
                let model_action = path
                    .strip_prefix("/v1beta/models/")
                    .or_else(|| path.strip_prefix("/v1/models/"))?;
                let (model, action) = model_action.split_once(':')?;
                if model.is_empty()
                    || model.contains('/')
                    || !matches!(action, "generateContent" | "streamGenerateContent")
                {
                    return None;
                }
                Self::Gemini(model)
            }
        })
    }
}

pub fn is_llm_target(target: &str) -> bool {
    if target.starts_with('/') {
        Endpoint::from_path(target).is_some()
    } else {
        target
            .parse::<Uri>()
            .is_ok_and(|uri| Endpoint::from_path(uri.path()).is_some())
    }
}

pub fn get_request_decoder(path: &str) -> Option<RequestDecoder<'_>> {
    let endpoint = Endpoint::from_path(path)?;
    let json = JsonDecoder::new();
    Some(match endpoint {
        Endpoint::ChatCompletions => {
            RequestDecoder::ChatCompletions(CompatibleOpenAIRequestDecoder::new(json))
        }
        Endpoint::Responses => RequestDecoder::Responses(OpenAIResponseRequestDecoder::new(json)),
        Endpoint::Messages => RequestDecoder::Messages(AnthropicRequestDecoder::new(json)),
        Endpoint::Gemini(model) => RequestDecoder::Gemini(GeminiRequestDecoder::new(json, model)),
        Endpoint::OllamaChat => RequestDecoder::OllamaChat(OllamaRequestDecoder::new(json)),
    })
}

pub(in crate::router) async fn respond(mut connection: Mut<'_, Connection>) -> io::Result<()> {
    let target = connection.url();
    let absolute_uri;
    let path = if target.starts_with('/') {
        target
    } else {
        absolute_uri = target.parse::<Uri>().map_err(io::Error::other)?;
        absolute_uri.path()
    };
    let response: &[u8] = if get_request_decoder(path).is_none() {
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    } else if connection.method() != Method::POST {
        b"HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    } else {
        b"HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    };
    connection.write_all(response).await.0
}
