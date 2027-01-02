use super::protocol::RequestProtocol;
use crate::{Connection, IO_BUFFER_BYTES, connection::RetentionWriteError, router::RouterError};
use codec::{
    decoder::{Decoder, DecoderError, DecoderStatus},
    json::{JsonDecoder, JsonToken},
};
use std::ops::Range;

pub(super) struct RequestMetadata {
    pub model: Option<String>,
    pub stream: bool,
    pub include_usage: bool,
    pub system: Option<SystemReplay>,
    pub native: NativeBody,
}

/// Byte positions the router rewrites when it forwards the body unchanged.
#[derive(Clone, Copy, Default)]
pub(super) struct NativeBody {
    /// First byte after the opening brace.
    pub start: usize,
    pub model: Option<(usize, usize)>,
    pub stream_usage: StreamUsage,
}

/// How a Chat request asks for usage in its stream.
#[derive(Clone, Copy, Default)]
pub(super) enum StreamUsage {
    #[default]
    Absent,
    Null {
        start: usize,
        end: usize,
    },
    /// Options without `include_usage`, starting after their opening brace.
    Options {
        start: usize,
        empty: bool,
    },
    Value {
        start: usize,
        end: usize,
    },
    /// The request already asks for usage, or only the provider can judge the value.
    Keep,
}

/// System content that the router decodes before the conversation, wherever the client put it.
#[derive(Clone, Copy)]
pub(super) struct SystemReplay {
    start: usize,
    end: usize,
    /// First byte of the conversation value.
    pub messages_start: usize,
}

impl SystemReplay {
    pub fn value_range(self) -> Range<usize> {
        self.start..self.end
    }
}

pub(super) async fn scan_request(
    connection: &mut Connection,
    protocol: &RequestProtocol,
    length: usize,
) -> Result<RequestMetadata, RouterError> {
    let mut scanner = RequestScanner::new(protocol);
    let mut json = JsonDecoder::new();
    let mut offset = 0;
    while offset < length {
        let chunk = connection
            .read_body_chunk((length - offset).min(IO_BUFFER_BYTES))
            .await
            .map_err(|error| match error.downcast::<RetentionWriteError>() {
                Ok(error) => RouterError::RetentionWrite(error.0),
                Err(error) => RouterError::ClientRead(error),
            })?;
        if chunk.is_empty() {
            return Err(RouterError::RequestDecode(DecoderError::IncompleteInput));
        }
        offset += chunk.len();
        scanner
            .scan(&mut json, chunk, offset, offset == length)
            .map_err(RouterError::RequestDecode)?;
    }
    json.finish()
        .map_err(|error| RouterError::RequestDecode(error.into()))?;
    Ok(scanner.finish())
}

struct RequestScanner<'a> {
    protocol: &'a RequestProtocol,
    metadata: RequestMetadata,
    depth: usize,
    in_stream_options: bool,
    system_start: Option<usize>,
    system_value: Option<Range<usize>>,
    messages_start: Option<usize>,
}

impl<'a> RequestScanner<'a> {
    fn new(protocol: &'a RequestProtocol) -> Self {
        Self {
            protocol,
            metadata: RequestMetadata {
                model: match protocol {
                    RequestProtocol::Gemini { model, .. } => Some(model.to_string()),
                    _ => None,
                },
                stream: protocol.stream_action(),
                include_usage: false,
                system: None,
                native: NativeBody::default(),
            },
            depth: 0,
            in_stream_options: false,
            system_start: None,
            system_value: None,
            messages_start: None,
        }
    }

    fn scan(
        &mut self,
        json: &mut JsonDecoder,
        mut input: &[u8],
        end: usize,
        eof: bool,
    ) -> Result<(), DecoderError> {
        loop {
            let source = input;
            match json.advance(&mut input, eof)? {
                DecoderStatus::Component(()) => {}
                DecoderStatus::NeedInput if !eof && input.is_empty() => return Ok(()),
                DecoderStatus::Finished if eof && input.is_empty() => return Ok(()),
                _ => return Err(DecoderError::IncompleteInput),
            }
            let position = end - input.len();
            let token = json.current(source)?;
            let opens = matches!(token, JsonToken::ObjectStart(_) | JsonToken::ArrayStart(_));
            let closes = matches!(token, JsonToken::ObjectEnd | JsonToken::ArrayEnd);
            match self.depth {
                0 if !matches!(token, JsonToken::ObjectStart(None)) => {
                    return Err(DecoderError::InvalidInput(
                        "request body must be a JSON object",
                    ));
                }
                0 => self.metadata.native.start = position,
                1 => self.top_level(token, position, json.current_string_bytes())?,
                2 => {
                    if self.in_stream_options {
                        self.stream_option(&token, position);
                    }
                    if closes {
                        self.in_stream_options = false;
                        if let Some(start) = self.system_start.take() {
                            self.system_value = Some(start..position);
                        }
                    }
                }
                _ => {}
            }
            self.depth += usize::from(opens);
            self.depth -= usize::from(closes);
        }
    }

    fn stream_option(&mut self, token: &JsonToken<'_>, end: usize) {
        let usage = &mut self.metadata.native.stream_usage;
        match *token {
            JsonToken::ObjectEnd => {}
            JsonToken::ValueBoolean(Some("include_usage"), true) => {
                self.metadata.include_usage = true;
                *usage = StreamUsage::Keep;
            }
            JsonToken::ValueBoolean(Some("include_usage"), false) => {
                self.metadata.include_usage = false;
                *usage = StreamUsage::Value {
                    start: end - "false".len(),
                    end,
                };
            }
            JsonToken::ValueNull(Some("include_usage")) => {
                *usage = StreamUsage::Value {
                    start: end - "null".len(),
                    end,
                };
            }
            _ if token.key() == Some("include_usage") => *usage = StreamUsage::Keep,
            _ => {
                if let StreamUsage::Options { empty, .. } = usage {
                    *empty = false;
                }
            }
        }
    }

    fn top_level(
        &mut self,
        token: JsonToken<'_>,
        end: usize,
        string_bytes: Option<usize>,
    ) -> Result<(), DecoderError> {
        match token {
            JsonToken::ValueString(Some("model"), value)
                if !matches!(self.protocol, RequestProtocol::Gemini { .. }) =>
            {
                if value.is_empty() || self.metadata.model.is_some() {
                    return Err(DecoderError::InvalidInput(
                        "expected one nonempty model name",
                    ));
                }
                self.metadata.model = Some(value.to_owned());
                let length = string_bytes.ok_or(DecoderError::InvalidState)?;
                self.metadata.native.model = Some((end - length, end));
            }
            token
                if token.key() == Some("model")
                    && !matches!(self.protocol, RequestProtocol::Gemini { .. }) =>
            {
                return Err(DecoderError::InvalidInput("model must be a string"));
            }
            JsonToken::ValueBoolean(Some("stream"), value)
                if !matches!(self.protocol, RequestProtocol::Gemini { .. }) =>
            {
                self.metadata.stream = value;
            }
            JsonToken::ObjectStart(Some("stream_options"))
                if matches!(self.protocol, RequestProtocol::ChatCompletions) =>
            {
                self.metadata.include_usage = false;
                self.metadata.native.stream_usage = StreamUsage::Options {
                    start: end,
                    empty: true,
                };
                self.in_stream_options = true;
            }
            JsonToken::ValueNull(Some("stream_options"))
                if matches!(self.protocol, RequestProtocol::ChatCompletions) =>
            {
                self.metadata.include_usage = false;
                self.metadata.native.stream_usage = StreamUsage::Null {
                    start: end - "null".len(),
                    end,
                };
            }
            token if token.key() == Some("stream_options") => {
                self.metadata.native.stream_usage = StreamUsage::Keep;
            }
            _ => {
                let start = match token {
                    JsonToken::ArrayStart(_) | JsonToken::ObjectStart(_) => end - 1,
                    JsonToken::ValueString(..) => {
                        end - string_bytes.ok_or(DecoderError::InvalidState)?
                    }
                    _ => return Ok(()),
                };
                let complete = matches!(token, JsonToken::ValueString(..));
                match (self.protocol, token.key()) {
                    (RequestProtocol::Messages, Some("messages"))
                    | (RequestProtocol::Responses, Some("input"))
                    | (RequestProtocol::Gemini { .. }, Some("contents")) => {
                        self.messages_start.get_or_insert(start);
                    }
                    (RequestProtocol::Messages, Some("system"))
                    | (RequestProtocol::Responses, Some("instructions"))
                    | (
                        RequestProtocol::Gemini { .. },
                        Some("systemInstruction" | "system_instruction"),
                    ) => {
                        if self.system_value.is_some() {
                            return Err(DecoderError::InvalidInput("duplicate system field"));
                        }
                        if complete {
                            self.system_value = Some(start..end);
                        } else {
                            self.system_start = Some(start);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> RequestMetadata {
        if let (Some(value), Some(messages_start)) = (self.system_value, self.messages_start) {
            self.metadata.system = Some(SystemReplay {
                start: value.start,
                end: value.end,
                messages_start,
            });
        }
        self.metadata
    }
}
