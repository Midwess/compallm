use super::super::super::parts::{Items, OutputParts};
use super::super::wire::{Candidate, Error, Usage};
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Collection, SSETextResponseComponent};
use crate::llm::text::response::sse::encoder::SseEncoder;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Chunk<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    response_id: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    model_version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<Candidates<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_metadata: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Error<'a>>,
}

struct Candidates<'a>(Items<Candidate<'a, OutputParts<'a>>>);

impl Serialize for Candidates<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for candidate in self.0.iter() {
            seq.serialize_element(candidate)?;
        }
        seq.end()
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a SSETextResponseComponent<S>> for Chunk<'a> {
    type Error = EncoderError;

    fn try_from(value: &'a SSETextResponseComponent<S>) -> Result<Self, Self::Error> {
        let metadata = value.metadata();
        if metadata.created.is_some()
            || metadata.provider.is_some()
            || metadata.system_fingerprint.is_some()
            || metadata.service_tier.is_some()
            || metadata.incomplete.is_some()
        {
            return Err(EncoderError::Unsupported("Gemini response metadata"));
        }
        let candidates = match value.choices() {
            None => None,
            Some(Collection::Single(choice)) => {
                let mut candidates = Items::default();
                candidates.push(Candidate::try_from(choice)?);
                Some(Candidates(candidates))
            }
            Some(Collection::Owned(choices)) if choices.is_empty() => None,
            Some(Collection::Owned(choices)) => {
                let mut candidates = Items::default();
                for choice in choices {
                    candidates.push(Candidate::try_from(choice)?);
                }
                Some(Candidates(candidates))
            }
            Some(Collection::View(_)) => {
                return Err(EncoderError::Unsupported("Gemini SSE candidate view"));
            }
        };
        if value.error().is_some()
            && (candidates.is_some()
                || value.usage().is_some()
                || !metadata.id.as_ref().is_empty()
                || !metadata.model.as_ref().is_empty())
        {
            return Err(EncoderError::Unsupported(
                "Gemini SSE error with response data",
            ));
        }
        Ok(Self {
            response_id: metadata.id.as_ref(),
            model_version: metadata.model.as_ref(),
            candidates,
            usage_metadata: value.usage().map(Usage::from),
            error: value.error().map(Error::from),
        })
    }
}

#[derive(Default)]
pub struct GeminiSseResponseEncoder {
    writer: SseEncoder,
    finished: bool,
    terminal: bool,
    pending_terminal: Option<bool>,
}

impl GeminiSseResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn finish(self) -> Result<(), EncoderError> {
        if self.finished {
            Ok(())
        } else {
            Err(EncoderError::IncompleteInput)
        }
    }
}

impl<S: AsRef<str>> Encoder<SSETextResponseComponent<S>> for GeminiSseResponseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut SSETextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        let Some(component) = component else {
            if self.writer.pending() {
                return Err(EncoderError::InvalidState);
            }
            self.finished = true;
            return Ok(EncoderStatus::Finished { written: 0 });
        };
        if self.finished || self.terminal {
            return Err(EncoderError::InvalidState);
        }
        let chunk = Chunk::try_from(&*component)?;
        let terminal = matches!(
            component,
            SSETextResponseComponent::Completed { .. } | SSETextResponseComponent::Error { .. }
        );
        if self
            .pending_terminal
            .is_some_and(|pending| pending != terminal)
        {
            return Err(EncoderError::InvalidState);
        }
        let status = if terminal && chunk.error.is_none() && chunk.usage_metadata.is_none() {
            if self.writer.pending() {
                return Err(EncoderError::InvalidState);
            }
            EncoderStatus::ComponentFinished { written: 0 }
        } else {
            self.writer.next(&chunk, output)?
        };
        self.terminal = terminal && matches!(status, EncoderStatus::ComponentFinished { .. });
        self.pending_terminal = self.writer.pending().then_some(terminal);
        Ok(status)
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.finish()
    }
}
