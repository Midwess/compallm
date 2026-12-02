use super::calls::{NativeCalls, OutputCalls};
use super::identity::Calls;
use crate::llm::text::component::{Content, Message, Role};
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum WireRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::ollama::request) struct MessageInput<'a> {
    role: WireRole,
    #[serde(borrow)]
    content: Option<Text<'a>>,
    #[serde(borrow)]
    thinking: Option<Text<'a>>,
    #[serde(borrow)]
    tool_name: Option<Text<'a>>,
    #[serde(borrow)]
    tool_calls: Option<NativeCalls<'a>>,
}

impl<'a> MessageInput<'a> {
    pub fn project(
        self,
        calls: &'a mut Calls,
        scratch: &'a mut Vec<u8>,
    ) -> Result<Message<&'a str>, &'static str> {
        let role = match self.role {
            WireRole::System => Role::System,
            WireRole::User => Role::User,
            WireRole::Assistant => Role::Assistant,
            WireRole::Tool => Role::Tool,
        };
        if role != Role::Assistant && (self.tool_calls.is_some() || self.thinking.is_some()) {
            return Err("Ollama tool calls and thinking require an assistant message");
        }
        if (role == Role::Tool) != self.tool_name.is_some() {
            return Err("invalid Ollama tool result");
        }
        if self.content.is_none() && self.tool_calls.is_none() && self.thinking.is_none() {
            return Err("missing Ollama message content");
        }
        let (tool_call_id, tool_calls) = match (self.tool_name, self.tool_calls) {
            (Some(name), None) => (Some(calls.match_name(name.0)?), None),
            (None, Some(native)) => (None, native.project(calls, scratch)?),
            (None, None) => (None, None),
            _ => return Err("invalid Ollama tool result"),
        };
        Ok(Message {
            role,
            content: self.content.map(|text| Content::Text(text.0)),
            tool_calls,
            tool_call_id,
            reasoning: None,
            reasoning_content: self.thinking.map(|text| text.0),
            reasoning_details: None,
        })
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::ollama::request) struct MessageOutput<'a, S> {
    role: WireRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<OutputCalls<'a, S>>,
}

impl<'a, S: AsRef<str>> MessageOutput<'a, S> {
    pub fn new(
        value: &'a Message<S>,
        calls: &'a Calls,
    ) -> Result<(Self, Option<usize>), &'static str> {
        let role = match value.role {
            Role::System => WireRole::System,
            Role::User => WireRole::User,
            Role::Assistant => WireRole::Assistant,
            Role::Tool => WireRole::Tool,
            Role::Developer => return Err("unsupported Ollama role"),
        };
        let content = match &value.content {
            Some(Content::Text(text)) => Some(text.as_ref()),
            Some(Content::Null) | None => None,
            _ => return Err("unsupported Ollama message content"),
        };
        let thinking = value
            .reasoning_content
            .as_ref()
            .or(value.reasoning.as_ref())
            .map(AsRef::as_ref);
        if value.role != Role::Assistant && (value.tool_calls.is_some() || thinking.is_some()) {
            return Err("Ollama thinking and calls require an assistant message");
        }
        let (matched, tool_name) = if value.role == Role::Tool {
            let (index, name) = calls.find_id(
                value
                    .tool_call_id
                    .as_ref()
                    .ok_or("missing tool result ID")?
                    .as_ref(),
            )?;
            (Some(index), Some(name))
        } else {
            if value.tool_call_id.is_some() {
                return Err("unexpected Ollama result ID");
            }
            (None, None)
        };
        if content.is_none() && thinking.is_none() && value.tool_calls.is_none() {
            return Err("empty Ollama message");
        }
        Ok((
            Self {
                role,
                content,
                thinking,
                tool_name,
                tool_calls: value.tool_calls.as_ref().map(OutputCalls),
            },
            matched,
        ))
    }

    pub fn remember_calls(value: &Message<S>, calls: &mut Calls) -> Result<(), &'static str> {
        if let Some(items) = &value.tool_calls {
            OutputCalls(items).each(|_, id, name, _| calls.insert(Some(id), name).map(|_| ()))?;
        }
        Ok(())
    }
}
