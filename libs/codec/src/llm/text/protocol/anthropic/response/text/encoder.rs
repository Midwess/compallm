use super::super::wire::{ErrorOutput, StopReason, UsageOutput};
use super::component::{ContentBlock, ThinkingBlock, is_hosted_tool_block};
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{
    CitationFormat, Content, ObjectMessage, ReasoningDetailContent, TextResponseComponent, ToolCall,
};
use crate::llm::text::protocol::anthropic::THINKING_FORMAT;
use crate::llm::text::response::{
    BufferedEncoder, Choice, Finish, Output, Summary, object_arguments, unique_id,
};
use serde::Serialize;

/// Writes one Messages response after the whole response is known.
#[derive(Default)]
pub struct AnthropicTextResponseEncoder {
    output: Output,
    summary: Summary,
    content: Vec<Part>,
    refused: bool,
    finish: Option<(Finish, Option<String>)>,
}

enum Part {
    Block(ContentBlock),
    /// Waits for the finish reason, which decides how to read incomplete arguments.
    Call(ToolCall),
}

#[derive(Serialize)]
struct Document<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    role: &'static str,
    model: &'a str,
    content: Vec<ContentBlock>,
    stop_reason: &'static str,
    stop_sequence: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<UsageOutput>,
}

#[derive(Serialize)]
struct ErrorDocument<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    error: ErrorOutput<'a>,
}

impl AnthropicTextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn component<S: AsRef<str> + Clone>(
        &mut self,
        component: &TextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        if let TextResponseComponent::HostedToolBlock(block) = component {
            if is_hosted_tool_block(block.borrowed()) {
                let block = JsonView::from_validated(block.as_ref().to_owned());
                self.content.push(Part::Block(ContentBlock::Hosted(block)));
            }
            return Ok(());
        }
        let Some(choice) = self.summary.read(component) else {
            return Ok(());
        };
        if choice.index != 0 {
            return Err(EncoderError::Unsupported("several response choices"));
        }
        self.add(choice)
    }

    fn add(&mut self, choice: Choice) -> Result<(), EncoderError> {
        if let Some(finish) = Finish::of(&choice) {
            self.finish = Some((finish, choice.native_finish_reason));
        }
        let output = choice.output;
        if output.audio.is_some() {
            return Err(EncoderError::Unsupported("audio output"));
        }
        for mut detail in output.owned_reasoning()? {
            // Anthropic can only check signatures and read encrypted reasoning of its own.
            if detail.format.as_deref() != Some(THINKING_FORMAT) {
                if detail.text().is_none() {
                    continue;
                }
                if let ReasoningDetailContent::Text { signature, .. } = &mut detail.content {
                    *signature = None;
                }
            }
            match self.content.last_mut() {
                Some(Part::Block(ContentBlock::Thinking(ThinkingBlock(last))))
                    if last.joins(&detail) =>
                {
                    last.push_text(&detail);
                }
                _ => self.push(ContentBlock::Thinking(ThinkingBlock(detail))),
            }
        }
        let calls = output.owned_calls()?;
        match output.message.content {
            None | Some(Content::Null) => {}
            Some(Content::Text(text)) => self.text(text, None),
            Some(Content::Object(part)) => self.part(part)?,
            Some(Content::Array(parts)) => {
                for part in parts {
                    self.part(part)?;
                }
            }
            Some(Content::TextBlocksView(_)) => {
                return Err(EncoderError::Unsupported("tool result in a response"));
            }
        }
        if let Some(refusal) = output.refusal.filter(|refusal| !refusal.is_empty()) {
            self.refused = true;
            self.text(refusal, None);
        }
        self.content.extend(calls.into_iter().map(Part::Call));
        Ok(())
    }

    fn part(&mut self, part: ObjectMessage) -> Result<(), EncoderError> {
        match part {
            ObjectMessage::AnnotatedText {
                text,
                citations,
                format: CitationFormat::Anthropic,
            } => self.text(text, Some(citations)),
            part => {
                let text = part.output_text()?.to_owned();
                self.text(text, None);
            }
        }
        Ok(())
    }

    fn text(&mut self, text: String, citations: Option<JsonView>) {
        if !text.is_empty() {
            self.push(ContentBlock::Text { text, citations });
        }
    }

    fn push(&mut self, block: ContentBlock) {
        self.content.push(Part::Block(block));
    }

    fn document(&mut self) -> Result<(), EncoderError> {
        let summary = std::mem::take(&mut self.summary);
        if let Some(error) = &summary.error {
            return self.output.json(&ErrorDocument {
                kind: "error",
                error: error.into(),
            });
        }
        let mut metadata = summary.metadata.ok_or(EncoderError::IncompleteInput)?;
        metadata.complete("msg_");
        let (finish, native) = summary
            .finishes
            .into_iter()
            .rev()
            .find_map(|(_, normalized, native)| {
                let reason = normalized.as_deref().or(native.as_deref())?;
                Some((Finish::from(reason), native))
            })
            .or(self.finish.take())
            .unwrap_or((Finish::Stop, None));
        let content = std::mem::take(&mut self.content);
        let calls = content.iter().any(|part| matches!(part, Part::Call(_)));
        let finish = finish.with_calls(calls).with_refusal(self.refused);
        let content = content
            .into_iter()
            .map(|part| match part {
                Part::Block(block) => Ok(block),
                Part::Call(call) => tool_use(call, finish),
            })
            .collect::<Result<_, _>>()?;
        self.output.json(&Document {
            id: &metadata.id,
            kind: "message",
            role: "assistant",
            model: &metadata.model,
            content,
            stop_reason: StopReason::encode(finish, native.as_deref()),
            stop_sequence: None,
            usage: summary.usage.as_ref().map(Into::into),
        })
    }
}

fn tool_use(call: ToolCall, finish: Finish) -> Result<ContentBlock, EncoderError> {
    if call.function.name.is_empty() {
        return Err(EncoderError::InvalidInput("tool call without a name"));
    }
    let input = object_arguments(call.function.arguments.as_ref(), Some(finish))?.to_owned();
    Ok(ContentBlock::ToolUse {
        input: JsonView::from_validated(input),
        id: if call.id.is_empty() {
            unique_id("call_")
        } else {
            call.id
        },
        name: call.function.name,
    })
}

impl<S: AsRef<str> + Clone> BufferedEncoder<TextResponseComponent<S>>
    for AnthropicTextResponseEncoder
{
    fn output(&mut self) -> &mut Output {
        &mut self.output
    }

    fn encode(&mut self, component: &TextResponseComponent<S>) -> Result<(), EncoderError> {
        self.component(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.document()
    }
}
