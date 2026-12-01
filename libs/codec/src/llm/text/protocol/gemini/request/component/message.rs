use crate::llm::text::component::{Content, Message, Role};
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum WireRole {
    #[default]
    User,
    Model,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartInput<'a> {
    #[serde(borrow)]
    text: Text<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct ContentInput<'a> {
    #[serde(default)]
    role: WireRole,
    #[serde(borrow)]
    parts: [PartInput<'a>; 1],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct InstructionInput<'a> {
    #[serde(rename = "role")]
    _role: Option<WireRole>,
    #[serde(borrow)]
    parts: [PartInput<'a>; 1],
}

fn message(role: Role, text: &str) -> Message<&str> {
    Message {
        role,
        content: Some(Content::Text(text)),
        tool_calls: None,
        tool_call_id: None,
        reasoning: None,
        reasoning_content: None,
        reasoning_details: None,
    }
}

impl<'a> From<ContentInput<'a>> for Message<&'a str> {
    fn from(value: ContentInput<'a>) -> Self {
        let role = match value.role {
            WireRole::User => Role::User,
            WireRole::Model => Role::Assistant,
        };
        message(role, value.parts[0].text.0)
    }
}

impl<'a> From<InstructionInput<'a>> for Message<&'a str> {
    fn from(value: InstructionInput<'a>) -> Self {
        message(Role::System, value.parts[0].text.0)
    }
}

#[derive(Serialize)]
struct PartOutput<'a> {
    text: &'a str,
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::gemini::request) struct ContentOutput<'a> {
    role: WireRole,
    parts: [PartOutput<'a>; 1],
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::gemini::request) struct InstructionOutput<'a> {
    parts: [PartOutput<'a>; 1],
}

fn parts<S: AsRef<str>>(value: &Message<S>) -> Result<[PartOutput<'_>; 1], ()> {
    if value.tool_calls.is_some()
        || value.tool_call_id.is_some()
        || value.reasoning.is_some()
        || value.reasoning_content.is_some()
        || value.reasoning_details.is_some()
    {
        return Err(());
    }
    let Some(Content::Text(text)) = &value.content else {
        return Err(());
    };
    Ok([PartOutput {
        text: text.as_ref(),
    }])
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for ContentOutput<'a> {
    type Error = ();

    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        Ok(Self {
            role: match value.role {
                Role::User => WireRole::User,
                Role::Assistant => WireRole::Model,
                _ => return Err(()),
            },
            parts: parts(value)?,
        })
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for InstructionOutput<'a> {
    type Error = ();

    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        if value.role != Role::System {
            return Err(());
        }
        Ok(Self {
            parts: parts(value)?,
        })
    }
}
