use super::super::{
    status::IncompleteWire,
    text::component::{ErrorWire, UsageWire},
};
use super::component::{Event, Item, Response};
use super::projection::CompletionProjection;
use crate::decoder::DecoderStatus;
use crate::json::{
    JsonArrayView, JsonContainer, JsonDecodeError, JsonDecoder, JsonObjectView, JsonToken, JsonView,
};
use crate::llm::text::component::{CompletionTokensDetails, PromptTokensDetails, ResponseUsage};
use crate::llm::text::response::{sse::decoder::SseFrameError, text::decoder::RetainedText};
use compallm_serde_rules::borrowed::Text;
use std::ops::Range;

type Span = Range<usize>;

#[derive(Default)]
struct Header {
    kind: Option<Span>,
    output_index: Option<u32>,
    content_index: Option<u32>,
    annotation_index: Option<u32>,
    summary_index: Option<u32>,
    item_id: Option<Span>,
    delta: Option<Span>,
    message: Option<Span>,
    annotation: Option<JsonView<Span>>,
    logprobs: Option<JsonView<Span>>,
}

#[derive(Default)]
struct ResponseFields {
    id: Option<Span>,
    model: Option<Span>,
    status: Option<Span>,
    created_at: Option<u64>,
    incomplete: Option<Option<Span>>,
    usage: Option<ResponseUsage<Span>>,
    error: Option<Span>,
}

#[derive(Default)]
struct ItemFields {
    kind: Option<Span>,
    id: Option<Span>,
    call_id: Option<Span>,
    name: Option<Span>,
    arguments: Option<Span>,
    encrypted_content: Option<Span>,
}

#[derive(Clone, Copy, Default)]
enum Section {
    #[default]
    Root,
    Response,
    Item,
}

#[derive(Clone, Copy)]
enum Capture {
    Annotation,
    Logprobs,
    Incomplete,
    Usage,
    Error,
}

#[derive(Default)]
struct Fields {
    header: Header,
    response: Option<ResponseFields>,
    item: Option<ItemFields>,
    section: Section,
    pending: Option<Capture>,
    skip: usize,
    open: bool,
    closed: bool,
}

pub(super) struct StreamedParser {
    projection: CompletionProjection,
    json: JsonContainer,
    fields: Fields,
    text: RetainedText,
    sealed: bool,
}

impl Default for StreamedParser {
    fn default() -> Self {
        Self {
            projection: CompletionProjection::default(),
            json: JsonContainer::new(JsonDecoder::new()),
            fields: Fields::default(),
            text: RetainedText::default(),
            sealed: false,
        }
    }
}

impl StreamedParser {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<(), SseFrameError> {
        if std::mem::take(&mut self.sealed) {
            self.json.restart_document();
            self.fields = Fields::default();
            self.text.clear();
        }
        self.projection.push(bytes, |bytes| {
            Ok(self
                .fields
                .read(&mut self.json, &mut self.text, bytes, false)?)
        })
    }

    pub(super) fn seal(&mut self) -> Result<(), SseFrameError> {
        self.projection.finish()?;
        self.projection = CompletionProjection::default();
        self.fields
            .read(&mut self.json, &mut self.text, &[], true)?;
        self.sealed = true;
        Ok(())
    }

    pub(super) fn event(&self) -> Result<Event<'_>, JsonDecodeError> {
        let text = &self.text;
        let str_at = |span: &Option<Span>| span.clone().map(|r| &text[r]);
        let required = |span: &Option<Span>| str_at(span).ok_or(JsonDecodeError::InvalidToken);
        let string = |span: &Option<Span>| str_at(span).map(Text);
        let view =
            |view: &Option<JsonView<Span>>| view.clone().map(|v| v.retain_validated(|r| &text[r]));
        let h = &self.fields.header;
        Ok(Event {
            kind: required(&h.kind)?,
            output_index: h.output_index,
            content_index: h.content_index,
            annotation_index: h.annotation_index,
            summary_index: h.summary_index,
            item_id: string(&h.item_id),
            delta: string(&h.delta),
            message: string(&h.message),
            annotation: view(&h.annotation).map(JsonObjectView),
            logprobs: view(&h.logprobs).map(JsonArrayView),
            item: self
                .fields
                .item
                .as_ref()
                .map(|i| {
                    Ok(Item {
                        kind: required(&i.kind)?,
                        id: string(&i.id),
                        call_id: string(&i.call_id),
                        name: string(&i.name),
                        arguments: string(&i.arguments),
                        encrypted_content: string(&i.encrypted_content),
                    })
                })
                .transpose()?,
            response: self
                .fields
                .response
                .as_ref()
                .map(|r| {
                    Ok(Response {
                        id: required(&r.id)?,
                        model: required(&r.model)?,
                        status: required(&r.status)?,
                        created_at: r.created_at.ok_or(JsonDecodeError::InvalidToken)?,
                        incomplete_details: r.incomplete.as_ref().map(|reason| IncompleteWire {
                            reason: string(reason),
                        }),
                        usage: r.usage.as_ref().map(|u| UsageWire {
                            input_tokens: u.prompt_tokens,
                            output_tokens: u.completion_tokens,
                            total_tokens: Some(u.total_tokens),
                            input_tokens_details: match &u.prompt_tokens_details {
                                Some(PromptTokensDetails::Reported(details)) => {
                                    Some(details.clone().retain_validated(|range| &text[range]))
                                }
                                _ => None,
                            },
                            output_tokens_details: match &u.completion_tokens_details {
                                Some(CompletionTokensDetails::Reported(details)) => {
                                    Some(details.clone().retain_validated(|range| &text[range]))
                                }
                                _ => None,
                            },
                        }),
                        error: str_at(&r.error).map(|message| ErrorWire { message }),
                    })
                })
                .transpose()?,
        })
    }
}

impl Fields {
    fn read(
        &mut self,
        json: &mut JsonContainer,
        text: &mut RetainedText,
        mut input: &[u8],
        eof: bool,
    ) -> Result<(), JsonDecodeError> {
        use JsonToken as T;
        loop {
            let source = input;
            if let Some(field) = self.pending {
                match json.advance_value(&mut input, eof)? {
                    DecoderStatus::NeedInput => return Ok(()),
                    DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                    DecoderStatus::Component(()) => {}
                }
                self.capture(field, json, text, source)?;
                self.pending = None;
                continue;
            }
            match json.advance(&mut input, eof)? {
                DecoderStatus::NeedInput => return Ok(()),
                DecoderStatus::Finished if self.closed => return Ok(()),
                DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                DecoderStatus::Component(()) => {}
            }
            let token = json.current(source)?;
            if crate::json::JsonToken::skip_nested(&mut self.skip, &token) {
                continue;
            }
            use Section as S;
            match (&token, self.section) {
                (T::ObjectStart(None), _) if !self.open => {
                    self.open = true;
                    continue;
                }
                _ if !self.open || self.closed => return Err(JsonDecodeError::InvalidToken),
                (T::ObjectEnd, S::Root) => {
                    self.closed = true;
                    continue;
                }
                (T::ObjectEnd, _) => {
                    self.section = S::Root;
                    continue;
                }
                (T::ObjectStart(Some("response")), S::Root) if self.response.is_none() => {
                    self.response = Some(ResponseFields::default());
                    self.section = S::Response;
                    continue;
                }
                (T::ObjectStart(Some("item")), S::Root) if self.item.is_none() => {
                    self.item = Some(ItemFields::default());
                    self.section = S::Item;
                    continue;
                }
                _ => {}
            }
            if let Some(field) = self.field(token, text)? {
                json.enter_value()?;
                self.pending = Some(field);
            }
        }
    }

    fn capture(
        &mut self,
        field: Capture,
        json: &JsonContainer,
        text: &mut RetainedText,
        source: &[u8],
    ) -> Result<(), JsonDecodeError> {
        match field {
            Capture::Annotation => {
                let JsonObjectView(view) = json.deserialize_current(source)?;
                self.header.annotation = Some(view.retain_validated(|v| text.push(v)));
            }
            Capture::Logprobs => {
                let JsonArrayView(view) = json.deserialize_current(source)?;
                self.header.logprobs = Some(view.retain_validated(|v| text.push(v)));
            }
            Capture::Incomplete => {
                let value: IncompleteWire<'_> = json.deserialize_current(source)?;
                self.response.as_mut().unwrap().incomplete =
                    Some(value.reason.map(|Text(v)| text.push(v)));
            }
            Capture::Usage => {
                let value: UsageWire<'_> = json.deserialize_current(source)?;
                self.response.as_mut().unwrap().usage =
                    Some(ResponseUsage::from(value).map_text(|v| text.push(v)));
            }
            Capture::Error => {
                let value: ErrorWire<'_> = json.deserialize_current(source)?;
                self.response.as_mut().unwrap().error = Some(text.push(value.message));
            }
        }
        Ok(())
    }

    fn field(
        &mut self,
        token: JsonToken<'_>,
        text: &mut RetainedText,
    ) -> Result<Option<Capture>, JsonDecodeError> {
        use JsonToken as T;
        let key = token.key();
        match self.section {
            Section::Root => {
                let h = &mut self.header;
                match key {
                    Some("type") => Self::string(&mut h.kind, token, text, false)?,
                    Some("item_id") => Self::string(&mut h.item_id, token, text, true)?,
                    Some("delta") => Self::string(&mut h.delta, token, text, true)?,
                    Some("message") => Self::string(&mut h.message, token, text, true)?,
                    Some("output_index") => Self::index(&mut h.output_index, token)?,
                    Some("content_index") => Self::index(&mut h.content_index, token)?,
                    Some("annotation_index") => Self::index(&mut h.annotation_index, token)?,
                    Some("summary_index") => Self::index(&mut h.summary_index, token)?,
                    Some("annotation")
                        if h.annotation.is_none() && matches!(token, T::ObjectStart(_)) =>
                    {
                        return Ok(Some(Capture::Annotation));
                    }
                    Some("logprobs")
                        if h.logprobs.is_none() && matches!(token, T::ArrayStart(_)) =>
                    {
                        return Ok(Some(Capture::Logprobs));
                    }
                    Some("annotation" | "logprobs" | "response" | "item") => Self::null(token)?,
                    _ => self.skip_unknown(token),
                }
            }
            Section::Response => {
                let r = self.response.as_mut().unwrap();
                match key {
                    Some("id") => Self::string(&mut r.id, token, text, false)?,
                    Some("model") => Self::string(&mut r.model, token, text, false)?,
                    Some("status") => Self::string(&mut r.status, token, text, false)?,
                    Some("created_at") if r.created_at.is_none() => {
                        let T::ValueNumber(_, n) = token else {
                            return Err(JsonDecodeError::InvalidToken);
                        };
                        r.created_at = Some(n.as_u64().ok_or(JsonDecodeError::InvalidToken)?);
                    }
                    Some("created_at") => return Err(JsonDecodeError::InvalidToken),
                    Some("incomplete_details")
                        if r.incomplete.is_none() && matches!(token, T::ObjectStart(_)) =>
                    {
                        return Ok(Some(Capture::Incomplete));
                    }
                    Some("usage") if r.usage.is_none() && matches!(token, T::ObjectStart(_)) => {
                        return Ok(Some(Capture::Usage));
                    }
                    Some("error") if r.error.is_none() && matches!(token, T::ObjectStart(_)) => {
                        return Ok(Some(Capture::Error));
                    }
                    Some("incomplete_details" | "usage" | "error") => Self::null(token)?,
                    _ => self.skip_unknown(token),
                }
            }
            Section::Item => {
                let i = self.item.as_mut().unwrap();
                match key {
                    Some("type") => Self::string(&mut i.kind, token, text, false)?,
                    Some("id") => Self::string(&mut i.id, token, text, true)?,
                    Some("call_id") => Self::string(&mut i.call_id, token, text, true)?,
                    Some("name") => Self::string(&mut i.name, token, text, true)?,
                    Some("arguments") => Self::string(&mut i.arguments, token, text, true)?,
                    Some("encrypted_content") => {
                        Self::string(&mut i.encrypted_content, token, text, true)?
                    }
                    _ => self.skip_unknown(token),
                }
            }
        }
        Ok(None)
    }

    fn skip_unknown(&mut self, token: JsonToken<'_>) {
        if matches!(token, JsonToken::ObjectStart(_) | JsonToken::ArrayStart(_)) {
            self.skip = 1;
        }
    }

    fn null(token: JsonToken<'_>) -> Result<(), JsonDecodeError> {
        if matches!(token, JsonToken::ValueNull(_)) {
            Ok(())
        } else {
            Err(JsonDecodeError::InvalidToken)
        }
    }

    fn string(
        slot: &mut Option<Span>,
        token: JsonToken<'_>,
        text: &mut RetainedText,
        optional: bool,
    ) -> Result<(), JsonDecodeError> {
        match token {
            JsonToken::ValueString(_, value) if slot.is_none() => *slot = Some(text.push(value)),
            JsonToken::ValueNull(_) if optional => {}
            _ => return Err(JsonDecodeError::InvalidToken),
        }
        Ok(())
    }

    fn index(slot: &mut Option<u32>, token: JsonToken<'_>) -> Result<(), JsonDecodeError> {
        match token {
            JsonToken::ValueNumber(_, n) if slot.is_none() => {
                *slot = Some(
                    n.as_u64()
                        .and_then(|n| n.try_into().ok())
                        .ok_or(JsonDecodeError::InvalidToken)?,
                )
            }
            JsonToken::ValueNull(_) => {}
            _ => return Err(JsonDecodeError::InvalidToken),
        }
        Ok(())
    }
}
