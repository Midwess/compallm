use crate::{Connection, router::RouterError};
use codec::llm::text::response::native::NativeProtocol;
use codec::{
    decoder::{Decoder, DecoderError, DecoderStatus},
    json::JsonDecoder,
    llm::text::component::TextRequestComponent,
    llm::text::protocol::{
        anthropic::request::AnthropicRequestDecoder,
        copenai::request::{
            CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestDecoderConfiguration,
        },
        gemini::request::GeminiRequestDecoder,
        ollama::request::OllamaRequestDecoder,
        openai_response::request::OpenAIResponseRequestDecoder,
    },
};
use compallm_core::catalog::configuration::Protocol as CatalogProtocol;
use http::Uri;
use sec::{Mut, Read};

pub(in crate::router) async fn detect_protocol(
    connection: Read<'_, Connection>,
    mut protocol: Mut<'_, Option<RequestProtocol>>,
) -> Result<(), RouterError> {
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
    Gemini { model: Box<str>, stream: bool },
    OllamaChat,
}

impl RequestProtocol {
    pub(super) fn stream_action(&self) -> bool {
        matches!(self, Self::Gemini { stream: true, .. })
    }

    pub(in crate::router) fn request_decoder(&self) -> RequestDecoder<'_> {
        self.as_protocol().request_decoder()
    }

    /// Returns the shared protocol when the provider accepts the client body unchanged.
    pub(super) fn native_to(&self, provider: CatalogProtocol) -> Option<NativeProtocol> {
        Some(match (self, provider) {
            (
                Self::ChatCompletions,
                CatalogProtocol::Openai | CatalogProtocol::Openrouter | CatalogProtocol::Xai,
            ) => NativeProtocol::ChatCompletions,
            (Self::Responses, CatalogProtocol::OpenaiResponses) => NativeProtocol::Responses,
            (Self::Messages, CatalogProtocol::Anthropic) => NativeProtocol::Messages,
            (Self::Gemini { .. }, CatalogProtocol::Gemini) => NativeProtocol::Gemini,
            _ => return None,
        })
    }

    pub(super) fn as_protocol(&self) -> Protocol<'_> {
        match self {
            Self::ChatCompletions => Protocol::ChatCompletions,
            Self::Responses => Protocol::Responses,
            Self::Messages => Protocol::Messages,
            Self::Gemini { model, .. } => Protocol::Gemini(model),
            Self::OllamaChat => Protocol::OllamaChat,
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

impl Decoder for RequestDecoder<'_> {
    type Component<'a>
        = TextRequestComponent<&'a str>
    where
        Self: 'a;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        match self {
            Self::ChatCompletions(decoder) => decoder.next(input, eof),
            Self::Responses(decoder) => decoder.next(input, eof),
            Self::Messages(decoder) => decoder.next(input, eof),
            Self::Gemini(decoder) => decoder.next(input, eof),
            Self::OllamaChat(decoder) => decoder.next(input, eof),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        match self {
            Self::ChatCompletions(decoder) => decoder.finish(),
            Self::Responses(decoder) => decoder.finish(),
            Self::Messages(decoder) => decoder.finish(),
            Self::Gemini(decoder) => decoder.finish(),
            Self::OllamaChat(decoder) => decoder.finish(),
        }
    }
}

impl<'path> Protocol<'path> {
    pub fn request_decoder(self) -> RequestDecoder<'path> {
        let json = JsonDecoder::new();
        match self {
            Self::ChatCompletions => {
                RequestDecoder::ChatCompletions(CompatibleOpenAIRequestDecoder::with_configuration(
                    json,
                    CompatibleOpenAIRequestDecoderConfiguration {
                        allow_matching_token_limit_aliases: true,
                    },
                ))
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
    let uri;
    let path = if target.starts_with('/') {
        target.split_once('?').map_or(target, |(path, _)| path)
    } else {
        uri = target.parse::<Uri>().ok()?;
        uri.path()
    };
    Some(match get_protocol(path)? {
        Protocol::ChatCompletions => RequestProtocol::ChatCompletions,
        Protocol::Responses => RequestProtocol::Responses,
        Protocol::Messages => RequestProtocol::Messages,
        Protocol::Gemini(model) => RequestProtocol::Gemini {
            model: model.into(),
            stream: path.ends_with(":streamGenerateContent"),
        },
        Protocol::OllamaChat => RequestProtocol::OllamaChat,
    })
}

pub fn is_llm_target(target: &str) -> bool {
    if target.starts_with('/') {
        get_protocol(target).is_some()
    } else {
        target
            .parse::<Uri>()
            .is_ok_and(|uri| get_protocol(uri.path()).is_some())
    }
}
