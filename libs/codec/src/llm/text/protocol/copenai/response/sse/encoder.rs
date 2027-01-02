use super::component::Chunk;
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{
    Collection, Content, ResponseChoice, ResponseMetadata, ResponseUsage, Role,
    SSETextResponseComponent, TextDelta, ToolCallDelta,
};
use crate::llm::text::protocol::gemini::CALL_SIGNATURE;
use crate::llm::text::response::{
    BufferedEncoder, Citation, Few, Finish, Header, Output, StreamCitations, reasoning_text,
    unique_id,
};
use std::borrow::Cow;

/// Writes Chat completion chunks as the components arrive.
#[derive(Default)]
pub struct CompatibleOpenAISseResponseEncoder {
    output: Output,
    usage: StreamUsage,
    header: Header,
    choices: Vec<ChoiceState>,
    /// Citations of the first choice. Only Chat itself can stream several cited choices.
    citations: StreamCitations,
    failed: bool,
}

#[derive(Default)]
enum StreamUsage {
    #[default]
    Inline,
    Omit,
    Final(Option<Box<ResponseUsage>>),
}

struct ChoiceState {
    index: u32,
    started: bool,
    calls: bool,
    /// Calls without arguments so far. Clients parse the arguments as JSON.
    empty_calls: Vec<u32>,
    finished: bool,
}

impl ChoiceState {
    fn new(index: u32) -> Self {
        Self {
            index,
            started: false,
            calls: false,
            empty_calls: Vec::new(),
            finished: false,
        }
    }

    fn read_call<S: AsRef<str>>(&mut self, call: &ToolCallDelta<S>) {
        self.calls = true;
        let empty = call
            .arguments
            .as_ref()
            .is_none_or(|arguments| arguments.as_ref().trim().is_empty());
        if !empty {
            self.empty_calls.retain(|&index| index != call.index);
        } else if call.name.is_some() {
            self.empty_calls.push(call.index);
        }
    }

    /// Returns nothing for a delta that only has output Chat cannot express.
    fn choice<'a, T: AsRef<str>>(
        &mut self,
        source: &'a ResponseChoice<TextDelta<T>, T>,
        additions: &'a Additions<'_>,
    ) -> Option<Delta<'a>> {
        let delta = &source.output;
        let mut output = delta.chat_fields(&additions.text);
        if output.annotations.is_none() {
            output.annotations = additions
                .annotations
                .as_deref()
                .map(JsonView::from_validated);
        }
        if !additions.reasoning.is_empty() {
            output.reasoning_content = Some(&additions.reasoning);
        }
        if self.started {
            output.role = None;
        }
        self.started |= output.role.is_some();

        self.calls |= output
            .tool_calls
            .as_ref()
            .is_some_and(|calls| !calls.is_empty());
        let calls = match &mut output.tool_calls {
            Some(Collection::Single(call)) => std::slice::from_mut(call),
            Some(Collection::Owned(calls)) => calls,
            None | Some(Collection::View(_)) => &mut [],
        };
        for call in &mut *calls {
            self.read_call(call);
            if call.name.is_some() {
                call.arguments.get_or_insert("");
                if let Some((_, id)) = additions.call_ids.iter().find(|(i, _)| *i == call.index) {
                    call.id = Some(id);
                }
            }
        }
        for detail in match &mut output.reasoning_details {
            Some(Collection::Single(detail)) => std::slice::from_mut(detail),
            Some(Collection::Owned(details)) => details,
            None | Some(Collection::View(_)) => &mut [],
        } {
            if detail.format == Some(CALL_SIGNATURE) && detail.id.is_none() {
                detail.id = calls
                    .iter()
                    .find(|call| Some(call.index) == detail.index)
                    .and_then(|call| call.id);
            }
        }

        let finish = Finish::of(source).map(|finish| finish.with_calls(self.calls));
        if finish.is_some() {
            self.finished = true;
            output.tool_calls = self.complete_empty_calls(output.tool_calls.take());
        }
        let dropped = delta.hosted_tool_block.is_some() || delta.citation.is_some();
        if dropped && finish.is_none() && output == TextDelta::default() {
            return None;
        }
        let mut choice = choice(
            source.index,
            output,
            finish.map(Finish::name),
            source.native_finish_reason.as_ref().map(AsRef::as_ref),
        );
        choice.logprobs = source
            .logprobs
            .as_ref()
            .map(JsonView::borrowed)
            .filter(|logprobs| logprobs.members().is_some());
        Some(choice)
    }

    fn complete_empty_calls<'a>(
        &mut self,
        calls: Option<Collection<ToolCallDelta<&'a str>, &'a str>>,
    ) -> Option<Collection<ToolCallDelta<&'a str>, &'a str>> {
        let empty = std::mem::take(&mut self.empty_calls);
        if empty.is_empty() {
            return calls;
        }
        let mut calls = match calls {
            Some(Collection::Single(call)) => vec![call],
            Some(Collection::Owned(calls)) => calls,
            None | Some(Collection::View(_)) => Vec::new(),
        };
        for index in empty {
            match calls.iter_mut().find(|call| call.index == index) {
                Some(call) => call.arguments = Some("{}"),
                None => calls.push(ToolCallDelta {
                    index,
                    id: None,
                    kind: None,
                    name: None,
                    arguments: Some("{}"),
                }),
            }
        }
        Some(Collection::Owned(calls))
    }
}

/// Values that Chat clients read but the provider reported in another form.
struct Additions<'a> {
    text: Cow<'a, str>,
    reasoning: Cow<'a, str>,
    annotations: Option<String>,
    call_ids: Vec<(u32, String)>,
}

type Delta<'a> = ResponseChoice<TextDelta<&'a str>, &'a str>;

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

    fn state(&mut self, index: u32) -> &mut ChoiceState {
        let position = self
            .choices
            .iter()
            .position(|choice| choice.index == index)
            .unwrap_or_else(|| {
                self.choices.push(ChoiceState::new(index));
                self.choices.len() - 1
            });
        &mut self.choices[position]
    }

    fn keep_usage<S: AsRef<str>>(&mut self, usage: &ResponseUsage<S>) {
        if let StreamUsage::Final(saved) = &mut self.usage {
            let usage = usage.borrowed().map_text(str::to_owned);
            // Gemini repeats its usage in every chunk, so the box is reused.
            if let Some(saved) = saved {
                let earlier = std::mem::replace(&mut **saved, usage);
                saved.keep_details(earlier);
            } else {
                *saved = Some(Box::new(usage));
            }
        }
    }

    fn write<S: AsRef<str>>(
        &mut self,
        metadata: &ResponseMetadata<S>,
        choices: Option<Collection<Delta<'_>, &str>>,
        usage: Option<&ResponseUsage<S>>,
    ) -> Result<(), EncoderError> {
        self.header.start("chatcmpl-");
        let header = self.header.metadata();
        let usage = usage
            .filter(|_| matches!(self.usage, StreamUsage::Inline))
            .map(ResponseUsage::borrowed);
        self.output.event(
            None,
            &Chunk {
                metadata: &ResponseMetadata {
                    id: header.id.as_str(),
                    created: header.created,
                    model: header.model.as_str(),
                    provider: metadata.provider.as_ref().map(AsRef::as_ref),
                    system_fingerprint: metadata.system_fingerprint.as_ref().map(AsRef::as_ref),
                    service_tier: metadata.service_tier.as_ref().map(AsRef::as_ref),
                    incomplete: None,
                },
                choices: choices.as_ref(),
                usage: usage.as_ref(),
                error: None,
            },
        )
    }

    fn component<S: AsRef<str>>(
        &mut self,
        component: &SSETextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        use SSETextResponseComponent as C;
        if self.failed {
            return Err(EncoderError::InvalidState);
        }
        let metadata = component.metadata();
        let known = self.header.read(metadata);
        if let Some(error) = component.error() {
            self.failed = true;
            self.header.start("chatcmpl-");
            return self.output.event(
                None,
                &Chunk {
                    metadata: &self.header.metadata().as_borrowed(),
                    choices: None,
                    usage: None,
                    error: Some(&error.borrowed()),
                },
            );
        }
        if let Some(usage) = component.usage() {
            self.keep_usage(usage);
        }
        match component {
            C::Metadata(_) if known && self.choices.is_empty() => {
                self.state(0).started = true;
                let first = TextDelta {
                    role: Some(Role::Assistant),
                    content: Some(Content::Text("")),
                    ..Default::default()
                };
                self.write(
                    metadata,
                    Some(Collection::Single(choice(0, first, None, None))),
                    None,
                )
            }
            C::Metadata(_) | C::Error { .. } => Ok(()),
            C::Usage { usage, .. } => {
                if matches!(self.usage, StreamUsage::Inline) {
                    self.write(metadata, None, Some(usage))
                } else {
                    Ok(())
                }
            }
            C::Completed { usage, .. } => {
                let finish = metadata
                    .incomplete
                    .as_ref()
                    .map_or(Finish::Stop, Finish::from);
                let first = ResponseChoice {
                    index: 0,
                    output: TextDelta::<&str>::default(),
                    finish_reason: Some(finish.name()),
                    native_finish_reason: None,
                    logprobs: None,
                };
                if self.state(0).finished {
                    return match usage {
                        Some(usage) if matches!(self.usage, StreamUsage::Inline) => {
                            self.write(metadata, None, Some(usage))
                        }
                        _ => Ok(()),
                    };
                }
                self.deltas(metadata, std::slice::from_ref(&first), usage.as_ref())
            }
            C::Delta { usage, .. } => {
                self.deltas(metadata, component.typed_choices()?, usage.as_ref())
            }
        }
    }

    /// Writes one chunk for the choices that arrived together.
    fn deltas<T: AsRef<str>, S: AsRef<str>>(
        &mut self,
        metadata: &ResponseMetadata<S>,
        sources: &[ResponseChoice<TextDelta<T>, T>],
        usage: Option<&ResponseUsage<S>>,
    ) -> Result<(), EncoderError> {
        let additions = sources
            .iter()
            .map(|source| self.additions(source))
            .collect::<Result<Few<_>, _>>()?;
        let mut choices = sources
            .iter()
            .zip(&additions)
            .filter_map(|(source, additions)| self.state(source.index).choice(source, additions));
        let first = choices.next();
        let second = choices.next();
        let choices = match (first, second) {
            (Some(first), Some(second)) => Some(Collection::Owned(
                [first, second].into_iter().chain(choices).collect(),
            )),
            (first, _) => first.map(Collection::Single),
        };
        if choices.is_none() && usage.is_none() {
            return Ok(());
        }
        self.write(metadata, choices, usage)
    }

    fn additions<'a, T: AsRef<str>>(
        &mut self,
        source: &'a ResponseChoice<TextDelta<T>, T>,
    ) -> Result<Additions<'a>, EncoderError> {
        let delta = &source.output;
        let annotations = if source.index == 0 {
            let mut citations = self.citations.before(delta);
            citations.extend(self.citations.add(delta)?);
            if Finish::of(source).is_some() {
                citations.extend(self.citations.last());
            }
            Citation::chat_annotations(&citations)?
        } else {
            None
        };
        let plain = delta.reasoning.is_some() || delta.reasoning_content.is_some();
        let reasoning = if plain {
            Cow::Borrowed("")
        } else {
            reasoning_text(delta.reasoning()?)
        };
        Ok(Additions {
            text: delta.text()?,
            reasoning,
            annotations,
            call_ids: delta
                .calls()?
                .iter()
                .filter(|call| call.name.is_some() && call.id.as_deref().is_none_or(str::is_empty))
                .map(|call| (call.index, unique_id("call_")))
                .collect(),
        })
    }

    fn finalize(&mut self) -> Result<(), EncoderError> {
        if self.failed {
            return Ok(());
        }
        if self.choices.iter().any(|choice| !choice.finished) || self.choices.is_empty() {
            return Err(EncoderError::IncompleteInput);
        }
        if let StreamUsage::Final(usage) = &mut self.usage
            && let Some(usage) = usage.take()
        {
            self.output.event(
                None,
                &Chunk {
                    metadata: &self.header.metadata().as_borrowed(),
                    choices: None,
                    usage: Some(&usage.borrowed()),
                    error: None,
                },
            )?;
        }
        self.output.raw(b"data: [DONE]\n\n");
        Ok(())
    }
}

fn choice<'a>(
    index: u32,
    output: TextDelta<&'a str>,
    finish_reason: Option<&'a str>,
    native_finish_reason: Option<&'a str>,
) -> Delta<'a> {
    ResponseChoice {
        index,
        output,
        finish_reason,
        native_finish_reason,
        logprobs: None,
    }
}

impl<S: AsRef<str>> BufferedEncoder<SSETextResponseComponent<S>>
    for CompatibleOpenAISseResponseEncoder
{
    fn output(&mut self) -> &mut Output {
        &mut self.output
    }

    fn encode(&mut self, component: &SSETextResponseComponent<S>) -> Result<(), EncoderError> {
        self.component(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.finalize()
    }
}
