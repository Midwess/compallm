use super::{
    decode_request::RequestDecode,
    forward_request::UpstreamResponse,
    forward_response::{NativeForwarding, NativeFraming},
    protocol::RequestProtocol,
    response_string::ResponseString,
    select_provider::SelectedProvider,
};
use crate::router::RouterError;
use codec::llm::text::{
    protocol::{
        anthropic::response::{
            sse::{AnthropicSseResponseDecoder, AnthropicSseResponseEncoder},
            text::{AnthropicTextResponseDecoder, AnthropicTextResponseEncoder},
        },
        copenai::response::{
            sse::{CompatibleOpenAISseResponseDecoder, CompatibleOpenAISseResponseEncoder},
            text::{CompatibleOpenAITextResponseDecoder, CompatibleOpenAITextResponseEncoder},
        },
        gemini::response::{
            sse::{GeminiSseResponseDecoder, GeminiSseResponseEncoder},
            text::{GeminiTextResponseDecoder, GeminiTextResponseEncoder},
        },
        ollama::response::{ndjson::OllamaNdjsonResponseEncoder, text::OllamaTextResponseEncoder},
        openai_response::response::{
            sse::{OpenAIResponseSseDecoder, OpenAIResponseSseEncoder},
            text::{OpenAIResponseTextDecoder, OpenAIResponseTextEncoder},
        },
    },
    response::native::{NativeProtocol, NativeResponse},
};
use compallm_core::catalog::configuration::Protocol;
use sec::{Mut, Read};

/// The decoder of the provider response.
///
/// The streamed decoders carry the largest scratch of their protocol, so they
/// live behind a box and the enum stays the size of the completed decoders.
pub(in crate::router) enum ResponseDecoder {
    ChatJson(CompatibleOpenAITextResponseDecoder),
    ChatSse(Box<CompatibleOpenAISseResponseDecoder>),
    ResponsesJson(OpenAIResponseTextDecoder),
    ResponsesSse(Box<OpenAIResponseSseDecoder>),
    MessagesJson(AnthropicTextResponseDecoder),
    MessagesSse(Box<AnthropicSseResponseDecoder>),
    GeminiJson(GeminiTextResponseDecoder),
    GeminiSse(Box<GeminiSseResponseDecoder>),
}

/// The encoder of the client response.
pub(in crate::router) enum ResponseEncoder {
    Document(DocumentEncoder),
    Stream(StreamEncoder),
}

pub(in crate::router) enum DocumentEncoder {
    Chat(Box<CompatibleOpenAITextResponseEncoder>),
    Responses(Box<OpenAIResponseTextEncoder>),
    Messages(Box<AnthropicTextResponseEncoder>),
    Gemini(Box<GeminiTextResponseEncoder>),
    Ollama(Box<OllamaTextResponseEncoder>),
}

pub(in crate::router) enum StreamEncoder {
    Chat(Box<CompatibleOpenAISseResponseEncoder>),
    Responses(Box<OpenAIResponseSseEncoder>),
    Messages(Box<AnthropicSseResponseEncoder>),
    Gemini(Box<GeminiSseResponseEncoder>),
    Ollama(Box<OllamaNdjsonResponseEncoder>),
}

impl From<&RequestProtocol> for DocumentEncoder {
    fn from(protocol: &RequestProtocol) -> Self {
        match protocol {
            RequestProtocol::ChatCompletions => Self::Chat(Box::default()),
            RequestProtocol::Responses => Self::Responses(Box::default()),
            RequestProtocol::Messages => Self::Messages(Box::default()),
            RequestProtocol::Gemini { .. } => Self::Gemini(Box::default()),
            RequestProtocol::OllamaChat => Self::Ollama(Box::default()),
        }
    }
}

impl StreamEncoder {
    fn new(protocol: &RequestProtocol, include_usage: bool) -> Self {
        match protocol {
            RequestProtocol::ChatCompletions => Self::Chat(Box::new(
                CompatibleOpenAISseResponseEncoder::new().with_stream_usage(include_usage),
            )),
            RequestProtocol::Responses => Self::Responses(Box::default()),
            RequestProtocol::Messages => Self::Messages(Box::default()),
            RequestProtocol::Gemini { .. } => Self::Gemini(Box::default()),
            RequestProtocol::OllamaChat => Self::Ollama(Box::default()),
        }
    }
}

pub(in crate::router) struct ResponseCodecs {
    pub(super) body: ResponseBody,
    pub(super) headers: ResponseString,
}

pub(in crate::router) enum ResponseBody {
    Native(Box<NativeForwarding>),
    Translated {
        decoder: Box<ResponseDecoder>,
        encoder: ResponseEncoder,
    },
}

pub(in crate::router) async fn select_response_codec(
    upstream: Read<'_, Option<UpstreamResponse>>,
    selected: Read<'_, Result<SelectedProvider, RouterError>>,
    request: Read<'_, RequestDecode>,
    client_protocol: Read<'_, Option<RequestProtocol>>,
    mut codecs: Mut<'_, Option<ResponseCodecs>>,
) -> Result<(), RouterError> {
    let Some(upstream) = &*upstream else {
        return Ok(());
    };
    let (
        Ok(selected),
        RequestDecode::Decoded {
            stream,
            include_usage,
            ..
        },
    ) = (&*selected, &*request)
    else {
        return Err(RouterError::State(
            "upstream response has no request configuration",
        ));
    };
    let client_protocol = client_protocol
        .as_ref()
        .ok_or(RouterError::State("client protocol missing"))?;
    let client_stream = *stream;
    let upstream_stream = if selected.target.protocol == Protocol::Gemini {
        upstream.gemini_stream
    } else {
        client_stream
    };
    let headers = match (client_protocol, client_stream) {
        (_, false) => ResponseString::Json,
        (RequestProtocol::OllamaChat, true) => ResponseString::Ndjson,
        (_, true) => ResponseString::Sse,
    };
    if client_stream == upstream_stream
        && let Some(protocol) = client_protocol.native_to(selected.target.protocol)
    {
        let framing = match (protocol, client_stream) {
            (_, false) => NativeFraming::Json,
            (NativeProtocol::ChatCompletions, true) if !*include_usage => {
                NativeFraming::SseWithoutUsage
            }
            (_, true) => NativeFraming::Sse,
        };
        *codecs = Some(ResponseCodecs {
            body: ResponseBody::Native(Box::new(NativeForwarding::new(
                NativeResponse::new(protocol),
                framing,
            ))),
            headers,
        });
        return Ok(());
    }
    let upstream_decoder = match (selected.target.protocol, upstream_stream) {
        (Protocol::Openai | Protocol::Openrouter | Protocol::Xai, false) => {
            ResponseDecoder::ChatJson(CompatibleOpenAITextResponseDecoder::new())
        }
        (Protocol::Openai | Protocol::Openrouter | Protocol::Xai, true) => {
            ResponseDecoder::ChatSse(Box::new(
                CompatibleOpenAISseResponseDecoder::new().allow_eof_after_finish_reason(),
            ))
        }
        (Protocol::OpenaiResponses, false) => {
            ResponseDecoder::ResponsesJson(OpenAIResponseTextDecoder::new())
        }
        (Protocol::OpenaiResponses, true) => {
            ResponseDecoder::ResponsesSse(Box::new(OpenAIResponseSseDecoder::new()))
        }
        (Protocol::Anthropic, false) => {
            ResponseDecoder::MessagesJson(AnthropicTextResponseDecoder::new())
        }
        (Protocol::Anthropic, true) => {
            ResponseDecoder::MessagesSse(Box::new(AnthropicSseResponseDecoder::new()))
        }
        (Protocol::Gemini, false) => ResponseDecoder::GeminiJson(GeminiTextResponseDecoder::new()),
        (Protocol::Gemini, true) => {
            ResponseDecoder::GeminiSse(Box::new(GeminiSseResponseDecoder::new()))
        }
        (Protocol::Minimax, _) => {
            return Err(RouterError::Unsupported("upstream response protocol"));
        }
    };
    let encoder = if client_stream {
        ResponseEncoder::Stream(StreamEncoder::new(client_protocol, *include_usage))
    } else {
        ResponseEncoder::Document(client_protocol.into())
    };
    *codecs = Some(ResponseCodecs {
        body: ResponseBody::Translated {
            decoder: Box::new(upstream_decoder),
            encoder,
        },
        headers,
    });
    Ok(())
}
