use super::component::ResultInput;
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::JsonDecoder;
use crate::llm::text::component::{Content, Message, Role, TextRequestComponent};
use std::ops::Range;

#[derive(Clone, Copy, Debug)]
pub struct AnthropicSystemLocation {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) messages_start: usize,
}

impl AnthropicSystemLocation {
    pub fn value_range(self) -> Range<usize> {
        self.start..self.end
    }

    pub fn messages_start(self) -> usize {
        self.messages_start
    }
}

/// Decodes just the value of a top-level `system` field from retained input.
#[derive(Default)]
pub struct AnthropicSystemDecoder {
    json: JsonDecoder,
    decoded: bool,
}

impl Decoder for AnthropicSystemDecoder {
    type Component<'a> = TextRequestComponent<&'a str>;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        if self.decoded {
            return match self.json.advance(input, eof)? {
                DecoderStatus::Finished => Ok(DecoderStatus::Finished),
                DecoderStatus::NeedInput => Ok(DecoderStatus::NeedInput),
                DecoderStatus::Component(()) => {
                    Err(DecoderError::InvalidInput("trailing system value"))
                }
            };
        }
        match self.json.deserialize_next::<ResultInput<'_>>(input, eof)? {
            DecoderStatus::Component(ResultInput(content)) => {
                self.decoded = true;
                Ok(DecoderStatus::Component(system_message(content)))
            }
            DecoderStatus::NeedInput => Ok(DecoderStatus::NeedInput),
            DecoderStatus::Finished => Err(DecoderError::IncompleteInput),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        if !self.decoded {
            return Err(DecoderError::IncompleteInput);
        }
        self.json.finish().map_err(Into::into)
    }
}

pub(super) fn system_message(content: Content<&str>) -> TextRequestComponent<&str> {
    TextRequestComponent::Message(Message {
        role: Role::System,
        content: Some(content),
        tool_calls: None,
        tool_call_id: None,
        reasoning: None,
        reasoning_content: None,
        reasoning_details: None,
    })
}
