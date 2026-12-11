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
use http::Uri;
use sec::{Mut, Read};
use std::io;

pub(in crate::router) async fn detect_protocol(
    connection: Read<'_, Connection>,
    mut protocol: Mut<'_, Option<RequestProtocol>>,
) -> io::Result<()> {
    *protocol = request_protocol(connection.url());
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol<'path> {
    ChatCompletions,
    Responses,
    Messages,
    Gemini(&'path str),
    OllamaChat,
}

pub(in crate::router) enum RequestProtocol {
    ChatCompletions,
    Responses,
    Messages,
    Gemini,
    OllamaChat,
}

impl From<Protocol<'_>> for RequestProtocol {
    fn from(protocol: Protocol<'_>) -> Self {
        match protocol {
            Protocol::ChatCompletions => Self::ChatCompletions,
            Protocol::Responses => Self::Responses,
            Protocol::Messages => Self::Messages,
            Protocol::Gemini(_) => Self::Gemini,
            Protocol::OllamaChat => Self::OllamaChat,
        }
    }
}

pub enum RequestDecoder<'path> {
    ChatCompletions(CompatibleOpenAIRequestDecoder),
    Responses(OpenAIResponseRequestDecoder),
    Messages(AnthropicRequestDecoder),
    Gemini(GeminiRequestDecoder<'path>),
    OllamaChat(OllamaRequestDecoder),
}

impl<'path> Protocol<'path> {
    pub fn request_decoder(self) -> RequestDecoder<'path> {
        let json = JsonDecoder::new();
        match self {
            Self::ChatCompletions => {
                RequestDecoder::ChatCompletions(CompatibleOpenAIRequestDecoder::new(json))
            }
            Self::Responses => RequestDecoder::Responses(OpenAIResponseRequestDecoder::new(json)),
            Self::Messages => RequestDecoder::Messages(AnthropicRequestDecoder::new(json)),
            Self::Gemini(model) => RequestDecoder::Gemini(GeminiRequestDecoder::new(json, model)),
            Self::OllamaChat => RequestDecoder::OllamaChat(OllamaRequestDecoder::new(json)),
        }
    }
}

pub fn get_protocol(path: &str) -> Option<Protocol<'_>> {
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    Some(match path {
        "/v1/chat/completions" => Protocol::ChatCompletions,
        "/v1/responses" => Protocol::Responses,
        "/v1/messages" => Protocol::Messages,
        "/api/chat" => Protocol::OllamaChat,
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
            Protocol::Gemini(model)
        }
    })
}

fn request_protocol(target: &str) -> Option<RequestProtocol> {
    if target.starts_with('/') {
        get_protocol(target).map(RequestProtocol::from)
    } else {
        let uri = target.parse::<Uri>().ok()?;
        get_protocol(uri.path()).map(RequestProtocol::from)
    }
}

pub fn is_llm_target(target: &str) -> bool {
    request_protocol(target).is_some()
}
