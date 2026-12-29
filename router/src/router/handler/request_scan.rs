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
}

#[derive(Clone, Copy)]
pub(super) struct SystemReplay {
    start: usize,
    end: usize,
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
                1 => self.top_level(token, position, json.current_string_bytes())?,
                2 => {
                    if self.in_stream_options
                        && let JsonToken::ValueBoolean(Some("include_usage"), value) = token
                    {
                        self.metadata.include_usage = value;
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
                self.in_stream_options = true;
            }
            JsonToken::ValueNull(Some("stream_options"))
                if matches!(self.protocol, RequestProtocol::ChatCompletions) =>
            {
                self.metadata.include_usage = false;
            }
            JsonToken::ArrayStart(Some("messages"))
                if matches!(self.protocol, RequestProtocol::Messages) =>
            {
                self.messages_start.get_or_insert(end - 1);
            }
            JsonToken::ArrayStart(Some("system")) | JsonToken::ValueString(Some("system"), _)
                if matches!(self.protocol, RequestProtocol::Messages) =>
            {
                if self.system_value.is_some() {
                    return Err(DecoderError::InvalidInput("duplicate system field"));
                }
                if matches!(token, JsonToken::ArrayStart(_)) {
                    self.system_start = Some(end - 1);
                } else {
                    let length = string_bytes.ok_or(DecoderError::InvalidState)?;
                    self.system_value = Some(end - length..end);
                }
            }
            _ => {}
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
