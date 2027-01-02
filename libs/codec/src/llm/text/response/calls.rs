use super::finish::Finish;
use super::header::unique_id;
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{ReasoningDetailContent, TextDelta};

pub(in crate::llm::text) struct Call {
    pub index: u32,
    /// The identifier from the provider, or a generated one.
    pub id: String,
    /// Whether the provider left out the identifier.
    pub generated_id: bool,
    pub name: String,
    pub arguments: String,
    /// The Gemini thought signature.
    pub signature: Option<String>,
    key: u32,
    /// The component that started the call.
    component: u64,
    sent: usize,
}

impl Call {
    pub(in crate::llm::text) fn object(
        &self,
        finish: Option<Finish>,
    ) -> Result<&str, EncoderError> {
        object_arguments(&self.arguments, finish)
    }
}

/// Returns tool arguments for a format that needs a JSON object.
///
/// The output limit can cut a call short. Its arguments are then empty, because the finish
/// reason already tells the client.
pub(in crate::llm::text) fn object_arguments(
    arguments: &str,
    finish: Option<Finish>,
) -> Result<&str, EncoderError> {
    if is_object(arguments) {
        Ok(arguments)
    } else if finish == Some(Finish::Length) || arguments.trim().is_empty() {
        Ok("{}")
    } else {
        Err(EncoderError::InvalidInput(
            "tool arguments are not a JSON object",
        ))
    }
}

/// The next part of the current tool call.
pub(in crate::llm::text) struct CallPart<'a> {
    pub call: &'a Call,
    pub started: bool,
    /// The arguments that no earlier part had.
    pub arguments: &'a str,
    pub ended: bool,
}

/// Puts streamed tool calls in order, because most formats cannot interleave arguments.
#[derive(Default)]
pub(in crate::llm::text) struct CallQueue {
    calls: Vec<Call>,
    /// The first call that is not complete.
    current: usize,
    open: bool,
    component: u64,
}

impl CallQueue {
    /// Whether the response has had any tool call.
    pub(in crate::llm::text) fn any(&self) -> bool {
        !self.calls.is_empty()
    }

    pub(in crate::llm::text) fn push<S: AsRef<str>>(
        &mut self,
        delta: &TextDelta<S>,
    ) -> Result<(), EncoderError> {
        self.component += 1;
        for call in delta.calls()? {
            let text = |value: Option<std::borrow::Cow<'_, str>>| {
                value.filter(|value| !value.is_empty()).map(String::from)
            };
            let (id, name) = (text(call.id), text(call.name));
            self.add(
                call.index,
                id,
                name,
                call.arguments.as_deref().unwrap_or_default(),
            )?;
        }
        for (key, detail) in delta.call_signatures() {
            if let ReasoningDetailContent::Encrypted { data } = &detail.content
                && let Some(call) = self
                    .calls
                    .iter_mut()
                    .rfind(|call| call.key == key && call.component == self.component)
            {
                call.signature = Some(data.as_ref().to_owned());
            }
        }
        Ok(())
    }

    fn add(
        &mut self,
        key: u32,
        id: Option<String>,
        name: Option<String>,
        arguments: &str,
    ) -> Result<(), EncoderError> {
        let component = self.component;
        let position = self
            .calls
            .iter()
            .rposition(|call| call.key == key)
            .filter(|&position| {
                let call = &self.calls[position];
                // Some Chat providers repeat the name in every fragment of a call.
                name.is_none()
                    || match (call.generated_id, &id) {
                        (false, Some(id)) => call.id == *id,
                        (false, None) => true,
                        (true, Some(_)) => call.arguments.is_empty(),
                        (true, None) => call.component == component,
                    }
            });
        if let Some(position) = position {
            if position >= self.current {
                self.calls[position].arguments.push_str(arguments);
            } else if !arguments.trim().is_empty() {
                return Err(EncoderError::InvalidInput(
                    "arguments for a completed tool call",
                ));
            }
            return Ok(());
        }
        self.calls.push(Call {
            index: u32::try_from(self.calls.len())
                .map_err(|_| EncoderError::LimitExceeded("tool call count"))?,
            generated_id: id.is_none(),
            id: id.unwrap_or_else(|| unique_id("call_")),
            name: name.ok_or(EncoderError::InvalidInput("tool call without a name"))?,
            arguments: arguments.to_owned(),
            signature: None,
            key,
            component,
            sent: 0,
        });
        Ok(())
    }

    /// Returns the next part that is ready.
    ///
    /// A call ends when the next one starts and its arguments are complete, or when `flush`
    /// is set because other output follows.
    pub(in crate::llm::text) fn next_part(&mut self, flush: bool) -> Option<CallPart<'_>> {
        self.advance(flush, false)
    }

    fn advance(&mut self, flush: bool, whole: bool) -> Option<CallPart<'_>> {
        let position = self.current;
        let more = position + 1 < self.calls.len();
        let call = self.calls.get_mut(position)?;
        let ended = flush || ((more || whole) && is_object(&call.arguments));
        if ended && call.arguments.trim().is_empty() {
            call.arguments.clear();
            call.arguments.push_str("{}");
            call.sent = 0;
        }
        let started = !self.open;
        let sent = std::mem::replace(&mut call.sent, call.arguments.len());
        if !started && !ended && sent == call.sent {
            return None;
        }
        self.open = !ended;
        self.current += usize::from(ended);
        let call = &self.calls[position];
        Some(CallPart {
            call,
            started,
            arguments: &call.arguments[sent..],
            ended,
        })
    }

    /// Returns the next complete call, for formats that send calls whole.
    pub(in crate::llm::text) fn next_call(&mut self, flush: bool) -> Option<&Call> {
        let position = self.current;
        self.advance(flush, true)
            .is_some_and(|part| part.ended)
            .then(|| &self.calls[position])
    }
}

fn is_object(source: &str) -> bool {
    // Most fragments end inside the object, so the full parse is rare.
    source.trim_ascii_end().ends_with('}') && JsonView::parse_object(source).is_some()
}
