use super::super::items::{ItemWriter, token_logprobs, with_details};
use super::super::serialize::{ErrorOutput, ResponseItemOutput, UsageOutput};
use super::super::status::IncompleteOutput;
use crate::encoder::EncoderError;
use crate::llm::text::component::{CompletionStatus, IncompleteReason, TextResponseComponent};
use crate::llm::text::response::{BufferedEncoder, Choice, Finish, Output, Summary};
use serde::Serialize;

/// Writes one Responses document after the whole response is known.
#[derive(Default)]
pub struct OpenAIResponseTextEncoder {
    writer: ItemWriter,
    summary: Summary,
    status: Option<CompletionStatus>,
    reason: Option<IncompleteReason>,
    finish: Option<Finish>,
}

#[derive(Serialize)]
struct Document<'a> {
    object: &'static str,
    id: &'a str,
    created_at: Option<u64>,
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'a str>,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    incomplete_details: Option<IncompleteOutput<'a>>,
    output: Vec<ResponseItemOutput<'a, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<UsageOutput<'a, String>>,
}

#[derive(Serialize)]
struct ErrorDocument<'a> {
    error: ErrorOutput<'a>,
}

impl OpenAIResponseTextEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn component<S: AsRef<str> + Clone>(
        &mut self,
        component: &TextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        match component {
            TextResponseComponent::CompletionStatus { status, .. } => {
                self.status = Some(*status);
                return Ok(());
            }
            TextResponseComponent::IncompleteReason { reason, .. } => {
                self.reason = Some(reason.to_owned_reason());
                return Ok(());
            }
            TextResponseComponent::Metadata(metadata) => {
                if let Some(reason) = &metadata.incomplete {
                    self.reason = Some(reason.to_owned_reason());
                }
            }
            _ => {}
        }
        match self.summary.read(component) {
            Some(choice) if choice.index != 0 => {
                Err(EncoderError::Unsupported("several response choices"))
            }
            Some(choice) => self.add(choice),
            None => Ok(()),
        }
    }

    fn add(&mut self, choice: Choice) -> Result<(), EncoderError> {
        if let Some(finish) = Finish::of(&choice) {
            self.finish = Some(finish);
        }
        let output = choice.output;
        if output.audio.is_some() {
            return Err(EncoderError::Unsupported("audio output"));
        }
        if ResponseItemOutput::try_from(&output).is_ok() {
            return self.writer.keep(output);
        }
        for detail in output.owned_reasoning()? {
            self.writer.add_reasoning(&detail)?;
        }
        let start = self.writer.text_end();
        let logprobs = choice.logprobs.as_ref().and_then(token_logprobs);
        if let Some(content) = &output.message.content {
            self.writer
                .add_text(None, &content.joined_text()?, logprobs)?;
            for mut citation in output.citations() {
                citation.start += start;
                citation.end += start;
                self.writer.cite(&citation)?;
            }
        }
        self.writer
            .add_refusal(output.refusal.as_deref().unwrap_or_default())?;
        for call in output.owned_calls()? {
            self.writer.add_whole_call(call)?;
        }
        Ok(())
    }

    fn document(&mut self) -> Result<(), EncoderError> {
        let summary = std::mem::take(&mut self.summary);
        if let Some(error) = &summary.error {
            return self.writer.output.json(&ErrorDocument {
                error: error.into(),
            });
        }
        let mut metadata = summary.metadata.ok_or(EncoderError::IncompleteInput)?;
        metadata.complete("resp_");
        self.writer.close(false)?;
        let finish = summary
            .finishes
            .iter()
            .rev()
            .find_map(|(_, normalized, native)| normalized.as_deref().or(native.as_deref()))
            .filter(|_| self.reason.is_none())
            .map(Finish::from)
            .or(self.finish);
        // A Responses provider marks its own items, so only other providers need this.
        if let Some(reason) = finish.and_then(Finish::incomplete) {
            self.writer.mark_incomplete();
            self.reason.get_or_insert(reason);
        }
        let incomplete = self.reason.is_some() || self.status == Some(CompletionStatus::Incomplete);
        let usage = summary.usage.map(with_details);
        let items = self.writer.take_items();
        self.writer.output.json(&Document {
            object: "response",
            id: &metadata.id,
            created_at: metadata.created,
            model: &metadata.model,
            service_tier: metadata.service_tier.as_deref(),
            status: if incomplete {
                "incomplete"
            } else {
                "completed"
            },
            incomplete_details: self.reason.as_ref().map(Into::into),
            output: items
                .iter()
                .map(ResponseItemOutput::try_from)
                .collect::<Result<_, _>>()?,
            usage: usage.as_ref().map(Into::into),
        })
    }
}

impl<S: AsRef<str> + Clone> BufferedEncoder<TextResponseComponent<S>>
    for OpenAIResponseTextEncoder
{
    fn output(&mut self) -> &mut Output {
        &mut self.writer.output
    }

    fn encode(&mut self, component: &TextResponseComponent<S>) -> Result<(), EncoderError> {
        self.component(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.document()
    }
}
