use super::component::Chunk;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{
    Collection, ResponseMetadata, ResponseUsage, SSETextResponseComponent,
};
use crate::llm::text::response::sse::encoder::SseEncoder;
use serde::Serialize;

#[derive(Default)]
pub struct CompatibleOpenAISseResponseEncoder {
    sse: SseEncoder,
    usage: StreamUsage,
    terminal_error: bool,
    finalizing: bool,
    finished: bool,
    failed: bool,
    offset: usize,
    seen_content: bool,
    created: Option<u64>,
}

#[derive(Default)]
enum StreamUsage {
    #[default]
    Inline,
    Omit,
    Final(Option<Box<FinalUsage>>),
}

struct FinalUsage {
    metadata: ResponseMetadata,
    usage: ResponseUsage,
}

impl FinalUsage {
    fn new<S: AsRef<str>>(metadata: &ResponseMetadata<S>, usage: ResponseUsage) -> Self {
        let own = |text: &S| text.as_ref().to_owned();
        Self {
            metadata: ResponseMetadata {
                id: own(&metadata.id),
                created: metadata.created,
                model: own(&metadata.model),
                provider: metadata.provider.as_ref().map(own),
                system_fingerprint: metadata.system_fingerprint.as_ref().map(own),
                service_tier: metadata.service_tier.as_ref().map(own),
                incomplete: None,
            },
            usage,
        }
    }

    fn record<S: AsRef<str>>(
        saved: &mut Option<Box<Self>>,
        metadata: &ResponseMetadata<S>,
        usage: &ResponseUsage<S>,
    ) {
        let mut usage = usage.borrowed().map_text(str::to_owned);
        if let Some(saved) = saved {
            usage.prompt_tokens_details = usage
                .prompt_tokens_details
                .or_else(|| saved.usage.prompt_tokens_details.take());
            usage.completion_tokens_details = usage
                .completion_tokens_details
                .or_else(|| saved.usage.completion_tokens_details.take());
            saved.usage = usage;
        } else {
            *saved = Some(Box::new(Self::new(metadata, usage)));
        }
    }
}

impl CompatibleOpenAISseResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply the client's Chat stream usage setting instead of forwarding inline usage.
    pub fn with_stream_usage(mut self, include_usage: bool) -> Self {
        self.usage = if include_usage {
            StreamUsage::Final(None)
        } else {
            StreamUsage::Omit
        };
        self
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.sse.pending() && !self.finalizing {
            return Err(EncoderError::InvalidState);
        }
        self.finalizing = true;
        if self.finished || self.terminal_error {
            self.finished = true;
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        let mut count = 0;
        if let StreamUsage::Final(saved) = &mut self.usage
            && let Some(saved_usage) = saved.as_deref()
        {
            let chunk = Chunk {
                metadata: &saved_usage.metadata,
                choices: None,
                usage: Some(&saved_usage.usage),
                error: None,
                first_content: false,
                created: self.created.ok_or(EncoderError::InvalidState)?,
            };
            match self
                .sse
                .next(&chunk, output)
                .inspect_err(|_| self.failed = true)?
            {
                status @ EncoderStatus::NeedOutput { .. } => return Ok(status),
                EncoderStatus::ComponentFinished { written } => count = written,
                EncoderStatus::Finished { .. } => return Err(EncoderError::InvalidState),
            }
            *saved = None;
        }
        let (written, complete) =
            SseEncoder::write(b"data: [DONE]\n\n", &mut self.offset, &mut output[count..]);
        self.finished = complete;
        let written = count + written;
        if complete {
            Ok(EncoderStatus::Finished { written })
        } else {
            Ok(EncoderStatus::NeedOutput { written })
        }
    }
}

impl<S: Serialize + AsRef<str>> Encoder<SSETextResponseComponent<S>>
    for CompatibleOpenAISseResponseEncoder
{
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut SSETextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.failed {
            return Err(EncoderError::InvalidState);
        }
        if let Some(component) = component {
            if self.finalizing || (self.terminal_error && !self.sse.pending()) {
                return Err(EncoderError::InvalidState);
            }
            let metadata = component.metadata();
            if metadata.incomplete.is_some() {
                self.failed = true;
                return Err(EncoderError::InvalidInput(
                    "response-level incomplete status",
                ));
            }
            let created = metadata.created.unwrap_or_else(|| {
                *self
                    .created
                    .get_or_insert_with(ResponseMetadata::response_timestamp)
            });
            self.created.get_or_insert(created);
            if !self.sse.pending() {
                self.terminal_error = component.error().is_some();
                if let StreamUsage::Final(saved) = &mut self.usage
                    && let Some(usage) = component.usage()
                    && !self.terminal_error
                {
                    FinalUsage::record(saved, metadata, usage);
                }
                if !matches!(self.usage, StreamUsage::Inline)
                    && matches!(
                        component,
                        SSETextResponseComponent::Usage { .. }
                            | SSETextResponseComponent::Completed { usage: Some(_), .. }
                    )
                {
                    return Ok(EncoderStatus::ComponentFinished { written: 0 });
                }
            }
            let chunk = Chunk {
                metadata,
                choices: component.choices(),
                usage: component
                    .usage()
                    .filter(|_| matches!(self.usage, StreamUsage::Inline)),
                error: component.error(),
                first_content: !self.seen_content,
                created,
            };
            let status = self
                .sse
                .next(&chunk, output)
                .inspect_err(|_| self.failed = true)?;
            if matches!(status, EncoderStatus::ComponentFinished { .. }) {
                self.seen_content |= match component.choices() {
                    Some(Collection::Single(choice)) => choice.output.content.is_some(),
                    Some(Collection::Owned(choices)) => {
                        choices.iter().any(|choice| choice.output.content.is_some())
                    }
                    Some(Collection::View(_)) => true,
                    None => false,
                };
            }
            return Ok(status);
        }
        self.finalize(output)
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed {
            Err(EncoderError::InvalidState)
        } else if !self.finished {
            Err(EncoderError::IncompleteInput)
        } else {
            Ok(())
        }
    }
}
