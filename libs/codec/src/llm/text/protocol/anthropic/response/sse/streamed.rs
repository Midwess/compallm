use super::super::wire::{Error, Usage};
use super::component::{Block, Delta, Event, Message};
use crate::decoder::DecoderStatus;
use crate::json::{
    JsonArrayView, JsonContainer, JsonDecodeError, JsonDecoder, JsonObjectView, JsonToken, JsonView,
};
use crate::llm::text::response::text::decoder::RetainedText;
use compallm_serde_rules::borrowed::Text;
use std::ops::Range;

#[derive(Clone, Copy)]
enum Field {
    Usage,
    Citation,
    Block,
    Content,
}

#[derive(Default)]
struct Fields {
    kind: Option<Range<usize>>,
    id: Option<Range<usize>>,
    model: Option<Range<usize>>,
    role: Option<Range<usize>>,
    text: Option<Range<usize>>,
    name: Option<Range<usize>>,
    thinking: Option<Range<usize>>,
    signature: Option<Range<usize>>,
    data: Option<Range<usize>>,
    partial_json: Option<Range<usize>>,
    stop_reason: Option<Range<usize>>,
    usage: Option<Usage>,
    citations: Option<JsonView<Range<usize>>>,
    object: Option<JsonView<Range<usize>>>,
    content: bool,
}

#[derive(Clone, Copy)]
enum Section {
    Message,
    Delta,
    Error,
}

#[derive(Default)]
struct StoredEvent {
    root: Fields,
    message: Option<Fields>,
    block: Option<Fields>,
    block_source: Option<JsonView<Range<usize>>>,
    delta: Option<Fields>,
    error: Option<Fields>,
    index: Option<u32>,
    section: Option<Section>,
    pending: Option<Field>,
    skip: usize,
    open: bool,
    closed: bool,
}

impl StoredEvent {
    fn fields(&mut self) -> &mut Fields {
        match self.section {
            Some(Section::Message) => self.message.as_mut().unwrap(),
            Some(Section::Delta) => self.delta.as_mut().unwrap(),
            Some(Section::Error) => self.error.as_mut().unwrap(),
            None => &mut self.root,
        }
    }

    fn start(&mut self, section: Section) -> Result<(), JsonDecodeError> {
        let fields = match section {
            Section::Message => &mut self.message,
            Section::Delta => &mut self.delta,
            Section::Error => &mut self.error,
        };
        if fields.is_some() {
            return Err(JsonDecodeError::InvalidToken);
        }
        *fields = Some(Fields::default());
        self.section = Some(section);
        Ok(())
    }
}

pub(super) struct StreamedEvent {
    json: JsonContainer,
    text: RetainedText,
    event: StoredEvent,
    sealed: bool,
}

impl Default for StreamedEvent {
    fn default() -> Self {
        Self {
            json: JsonContainer::new(JsonDecoder::new()),
            text: RetainedText::default(),
            event: StoredEvent::default(),
            sealed: false,
        }
    }
}

impl StreamedEvent {
    pub(super) fn prepare(&mut self, source: &[u8]) -> Result<(), JsonDecodeError> {
        self.sealed = true;
        self.json.advance_document(source)
    }

    pub(super) fn push(&mut self, input: &[u8]) -> Result<(), JsonDecodeError> {
        if std::mem::replace(&mut self.sealed, false) {
            self.json.restart_document();
            self.text.clear();
            self.event = StoredEvent::default();
        }
        self.read(input, false)
    }

    pub(super) fn seal(&mut self) -> Result<(), JsonDecodeError> {
        self.read(&[], true)?;
        self.sealed = true;
        Ok(())
    }

    fn read(&mut self, mut input: &[u8], eof: bool) -> Result<(), JsonDecodeError> {
        use JsonToken as T;
        let event = &mut self.event;
        loop {
            let source = input;
            if let Some(pending) = event.pending {
                match self.json.advance_value(&mut input, eof)? {
                    DecoderStatus::NeedInput => return Ok(()),
                    DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                    DecoderStatus::Component(()) => {}
                }
                if matches!(pending, Field::Block) {
                    let JsonObjectView(raw) = self.json.deserialize_current(source)?;
                    let block: Block<'_> = self.json.deserialize_current(source)?;
                    let mut retain =
                        |text: Option<Text<'_>>| text.map(|Text(value)| self.text.push(value));
                    let mut fields = Fields {
                        id: retain(block.id),
                        name: retain(block.name),
                        text: retain(block.text),
                        thinking: retain(block.thinking),
                        signature: retain(block.signature),
                        data: retain(block.data),
                        ..Fields::default()
                    };
                    fields.kind = Some(self.text.push(block.kind));
                    fields.citations = block
                        .citations
                        .map(|v| v.0.retain_validated(|s| self.text.push(s)));
                    fields.object = block
                        .input
                        .map(|v| v.0.retain_validated(|s| self.text.push(s)));
                    event.block = Some(fields);
                    if super::super::wire::StopReason::is_hosted_tool_kind(block.kind) {
                        event.block_source = Some(raw.retain_validated(|s| self.text.push(s)));
                    }
                    event.pending = None;
                    continue;
                }
                let fields = event.fields();
                match pending {
                    Field::Usage => fields.usage = Some(self.json.deserialize_current(source)?),
                    Field::Content => {
                        self.json.deserialize_current::<[(); 0]>(source)?;
                        fields.content = true;
                    }
                    Field::Block => unreachable!(),
                    Field::Citation => {
                        let JsonObjectView(view) = self.json.deserialize_current(source)?;
                        fields.object = Some(view.retain_validated(|v| self.text.push(v)));
                    }
                }
                event.pending = None;
                continue;
            }
            match self.json.advance(&mut input, eof)? {
                DecoderStatus::NeedInput => return Ok(()),
                DecoderStatus::Finished if event.closed => return Ok(()),
                DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                DecoderStatus::Component(()) => {}
            }
            let token = self.json.current(source)?;
            if crate::json::JsonToken::skip_nested(&mut event.skip, &token) {
                continue;
            }
            match token {
                T::ObjectStart(None) if !event.open => {
                    event.open = true;
                    continue;
                }
                _ if !event.open || event.closed => return Err(JsonDecodeError::InvalidToken),
                T::ObjectEnd => {
                    if event.section.take().is_none() {
                        event.closed = true;
                    }
                    continue;
                }
                _ => {}
            }
            use Section as S;
            match (event.section, &token) {
                (None, T::ObjectStart(Some("message"))) => event.start(S::Message)?,
                (None, T::ObjectStart(Some("delta"))) => event.start(S::Delta)?,
                (None, T::ObjectStart(Some("error"))) => event.start(S::Error)?,
                (None, T::ValueNumber(Some("index"), value)) if event.index.is_none() => {
                    event.index = Some(
                        value
                            .as_u64()
                            .and_then(|n| n.try_into().ok())
                            .ok_or(JsonDecodeError::InvalidToken)?,
                    );
                }
                (section, token) => {
                    let field = match (section, token) {
                        (None | Some(S::Message), T::ObjectStart(Some("usage"))) => {
                            Some(Field::Usage)
                        }
                        (Some(S::Message), T::ArrayStart(Some("content"))) => Some(Field::Content),
                        (None, T::ObjectStart(Some("content_block"))) => Some(Field::Block),
                        (Some(S::Delta), T::ObjectStart(Some("citation"))) => Some(Field::Citation),
                        _ => None,
                    };
                    if let Some(field) = field {
                        let has_block = event.block.is_some();
                        let fields = event.fields();
                        let duplicate = match field {
                            Field::Usage => fields.usage.is_some(),
                            Field::Content => fields.content,
                            Field::Block => has_block,
                            Field::Citation => fields.object.is_some(),
                        };
                        if duplicate {
                            return Err(JsonDecodeError::InvalidToken);
                        }
                        self.json.enter_value()?;
                        event.pending = Some(field);
                        continue;
                    }
                    let fields = event.fields();
                    let slot = match (section, token.key()) {
                        (_, Some("type")) => Some(&mut fields.kind),
                        (Some(S::Message), Some("id")) => Some(&mut fields.id),
                        (Some(S::Message), Some("model")) => Some(&mut fields.model),
                        (Some(S::Message), Some("role")) => Some(&mut fields.role),
                        (Some(S::Delta), Some("text")) | (Some(S::Error), Some("message")) => {
                            Some(&mut fields.text)
                        }
                        (Some(S::Delta), Some("thinking")) => Some(&mut fields.thinking),
                        (Some(S::Delta), Some("signature")) => Some(&mut fields.signature),
                        (Some(S::Delta), Some("partial_json")) => Some(&mut fields.partial_json),
                        (Some(S::Delta), Some("stop_reason")) => Some(&mut fields.stop_reason),
                        _ => None,
                    };
                    if let Some(slot) = slot {
                        match token {
                            T::ValueString(_, value) if slot.is_none() => {
                                *slot = Some(self.text.push(value))
                            }
                            T::ValueNull(_) => {}
                            _ => return Err(JsonDecodeError::InvalidToken),
                        }
                    } else {
                        let known = matches!(
                            (section, token.key()),
                            (
                                None,
                                Some(
                                    "index"
                                        | "usage"
                                        | "message"
                                        | "content_block"
                                        | "delta"
                                        | "error"
                                )
                            ) | (Some(S::Message), Some("usage" | "content"))
                                | (Some(S::Delta), Some("citation"))
                        );
                        if known && !matches!(token, T::ValueNull(_)) {
                            return Err(JsonDecodeError::InvalidToken);
                        }
                        if matches!(token, T::ObjectStart(_) | T::ArrayStart(_)) {
                            event.skip = 1;
                        }
                    }
                }
            }
        }
    }

    pub(super) fn event<'a>(
        &'a self,
        source: Option<&'a [u8]>,
    ) -> Result<Event<'a>, JsonDecodeError> {
        if let Some(source) = source {
            let mut event: Event<'_> = self.json.deserialize_current(source)?;
            if event.content_block.as_ref().is_some_and(|block| {
                super::super::wire::StopReason::is_hosted_tool_kind(block.kind)
            }) {
                let JsonObjectView(raw) = self.json.deserialize_current(source)?;
                event.block_source = raw.member("content_block");
            }
            return Ok(event);
        }
        let e = &self.event;
        let string = |range: &Option<Range<usize>>| range.clone().map(|r| &self.text[r]);
        let required =
            |range: &Option<Range<usize>>| string(range).ok_or(JsonDecodeError::InvalidToken);
        let text = |range: &Option<Range<usize>>| string(range).map(Text);
        let view = |value: &Option<JsonView<Range<usize>>>| {
            value.clone().map(|v| v.retain_validated(|r| &self.text[r]))
        };
        Ok(Event {
            kind: required(&e.root.kind)?,
            index: e.index,
            block_source: view(&e.block_source),
            usage: e.root.usage,
            message: e
                .message
                .as_ref()
                .map(|m| {
                    if !m.content {
                        return Err(JsonDecodeError::InvalidToken);
                    }
                    Ok(Box::new(Message {
                        id: required(&m.id)?,
                        model: required(&m.model)?,
                        role: required(&m.role)?,
                        kind: required(&m.kind)?,
                        _content: [],
                        usage: m.usage,
                    }))
                })
                .transpose()?,
            content_block: e
                .block
                .as_ref()
                .map(|b| {
                    Ok(Box::new(Block {
                        kind: required(&b.kind)?,
                        text: text(&b.text),
                        id: text(&b.id),
                        name: text(&b.name),
                        thinking: text(&b.thinking),
                        signature: text(&b.signature),
                        data: text(&b.data),
                        citations: view(&b.citations).map(JsonArrayView),
                        input: view(&b.object).map(JsonObjectView),
                    }))
                })
                .transpose()?,
            delta: e.delta.as_ref().map(|d| Delta {
                kind: text(&d.kind),
                text: text(&d.text),
                partial_json: text(&d.partial_json),
                thinking: text(&d.thinking),
                signature: text(&d.signature),
                stop_reason: text(&d.stop_reason),
                citation: view(&d.object).map(JsonObjectView),
            }),
            error: e
                .error
                .as_ref()
                .map(|e| {
                    Ok(Error {
                        kind: required(&e.kind)?,
                        message: required(&e.text)?,
                    })
                })
                .transpose()?,
        })
    }
}
