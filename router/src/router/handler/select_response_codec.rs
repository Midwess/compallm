use super::{
    decode_request::RequestDecode, forward_request::UpstreamResponse, protocol::RequestProtocol,
    response_string::ResponseString, select_provider::SelectedProvider,
};
use crate::router::RouterError;
use codec::llm::text::protocol::{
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

pub(in crate::router) enum ResponseEncoder {
    ChatJson(CompatibleOpenAITextResponseEncoder),
    ChatSse(CompatibleOpenAISseResponseEncoder),
    ResponsesJson(OpenAIResponseTextEncoder),
    #[allow(dead_code, reason = "Responses SSE requires event adaptation")]
    ResponsesSse(OpenAIResponseSseEncoder),
    MessagesJson(AnthropicTextResponseEncoder),
    MessagesSse(AnthropicSseResponseEncoder),
    GeminiJson(GeminiTextResponseEncoder),
    GeminiSse(GeminiSseResponseEncoder),
    OllamaJson(OllamaTextResponseEncoder),
    OllamaNdjson(OllamaNdjsonResponseEncoder),
}

pub(in crate::router) struct ResponseCodecs {
    pub(super) decoder: ResponseDecoder,
    pub(super) encoder: ResponseEncoder,
    pub(super) headers: ResponseString,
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
    let client_encoder = match (client_protocol, client_stream) {
        (RequestProtocol::ChatCompletions, false) => {
            let encoder = CompatibleOpenAITextResponseEncoder::new();
            ResponseEncoder::ChatJson(if selected.target.protocol == Protocol::Anthropic {
                encoder.with_anthropic_blocks()
            } else {
                encoder
            })
        }
        (RequestProtocol::ChatCompletions, true) => ResponseEncoder::ChatSse(
            CompatibleOpenAISseResponseEncoder::new().with_stream_usage(*include_usage),
        ),
        (RequestProtocol::Responses, false) => {
            ResponseEncoder::ResponsesJson(OpenAIResponseTextEncoder::new())
        }
        (RequestProtocol::Responses, true) => {
            ResponseEncoder::ResponsesSse(OpenAIResponseSseEncoder::new())
        }
        (RequestProtocol::Messages, false) => {
            ResponseEncoder::MessagesJson(AnthropicTextResponseEncoder::new())
        }
        (RequestProtocol::Messages, true) => {
            ResponseEncoder::MessagesSse(AnthropicSseResponseEncoder::new())
        }
        (RequestProtocol::Gemini { .. }, false) => {
            ResponseEncoder::GeminiJson(GeminiTextResponseEncoder::new())
        }
        (RequestProtocol::Gemini { .. }, true) => {
            ResponseEncoder::GeminiSse(GeminiSseResponseEncoder::new())
        }
        (RequestProtocol::OllamaChat, false) => {
            ResponseEncoder::OllamaJson(OllamaTextResponseEncoder::new())
        }
        (RequestProtocol::OllamaChat, true) => {
            ResponseEncoder::OllamaNdjson(OllamaNdjsonResponseEncoder::new())
        }
    };
    let headers = match (client_protocol, client_stream) {
        (_, false) => ResponseString::Json,
        (RequestProtocol::OllamaChat, true) => ResponseString::Ndjson,
        (_, true) => ResponseString::Sse,
    };
    *codecs = Some(ResponseCodecs {
        decoder: upstream_decoder,
        encoder: client_encoder,
        headers,
    });
    Ok(())
}
