mod anthropic_cache_control;
mod collection;
pub use collection::Collection;
mod message;
mod provider;
mod reasoning;
mod response_format;
mod setting;
mod stop;
mod stream_options;
mod tool_choice;
mod tools;

pub use anthropic_cache_control::{AnthropicCacheControl, AnthropicCacheTtl};
pub use message::*;
pub use provider::Provider;
pub use reasoning::{Reasoning, ReasoningDisplay, ReasoningEffort};
pub use response_format::{JsonSchema, ResponseFormat};
pub use setting::{Setting, WebSearch};
pub use stop::Stop;
pub use stream_options::StreamOptions;
pub use tool_choice::ToolChoice;
pub use tools::{FunctionDefinition, ToolDefinition, ToolType};

/// Completed request data, independent of byte chunks and parser state.
#[derive(Clone, Debug, PartialEq)]
pub enum TextRequestComponent<S = String> {
    /// Identifies the model requested by the caller.
    Model(S),
    /// One conversation message, including text, tool calls/results, or reasoning history.
    Message(Message<S>),
    /// Declares the functions the model may request the caller to execute.
    Tools(Collection<ToolDefinition<S>, S>),
    /// Controls whether the model may, must, or must not call a tool, or selects one function.
    ToolChoice(ToolChoice<S>),
    /// Controls whether the model may request multiple tool calls in one turn.
    ParallelToolCalls(bool),
    /// Limits generated tokens, including reasoning tokens where the provider counts them.
    MaxTokens(u32),
    /// Controls reasoning generation and visibility independently of reasoning history.
    Reasoning(Reasoning),
    /// Nucleus sampling: considers tokens within this cumulative probability mass.
    TopP(f64),
    /// Limits sampling to the most likely K tokens; zero disables this filter.
    TopK(u32),
    /// Supplies text sequences at which generation should stop, or disables explicit stops.
    Stop(Stop<S>),
    /// Requests ordinary text, a JSON object, or JSON constrained by a supplied schema.
    ResponseFormat(ResponseFormat<S>),
    /// Configures provider routing requirements, such as support for requested parameters.
    Provider(Provider),
    /// Requests incremental response delivery instead of a single completed response.
    Stream(bool),
    /// Configures streamed response metadata, such as token usage; None represents explicit null.
    StreamOptions(Option<StreamOptions>),
    /// Continues a native OpenAI Responses conversation by response ID.
    PreviousResponseId(S),
    /// Identifies prior Chat Completions output for caller-side history lookup.
    PreviousCompletionId(S),
    /// Controls native Responses storage for later retrieval.
    Store(bool),
    /// Requests additional native Responses output fields as a JSON string array.
    Include(crate::json::JsonView<S>),
    /// Selects an existing native Responses conversation.
    ConversationId(S),
    /// Configures automatic prompt caching on Anthropic Messages requests.
    AnthropicCacheControl(AnthropicCacheControl),
    /// Adjusts sampling, identification, or a provider feature.
    Setting(Setting<S>),
    /// Input that has no meaning outside its own protocol. Encoders skip it.
    Omitted,
}

impl<S> TextRequestComponent<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> TextRequestComponent<T> {
        match self {
            Self::Model(value) => TextRequestComponent::Model(convert(value)),
            Self::Message(value) => TextRequestComponent::Message(value.map_text(&mut convert)),
            Self::Tools(values) => TextRequestComponent::Tools(match values {
                Collection::Single(value) => Collection::Single(value.map_text(&mut convert)),
                Collection::Owned(values) => Collection::Owned(
                    values
                        .into_iter()
                        .map(|value| value.map_text(&mut convert))
                        .collect(),
                ),
                Collection::View(view) => Collection::View(view.map_text(&mut convert)),
            }),
            Self::ToolChoice(value) => {
                TextRequestComponent::ToolChoice(value.map_text(&mut convert))
            }
            Self::ParallelToolCalls(value) => TextRequestComponent::ParallelToolCalls(value),
            Self::MaxTokens(value) => TextRequestComponent::MaxTokens(value),
            Self::Reasoning(value) => TextRequestComponent::Reasoning(value),
            Self::TopP(value) => TextRequestComponent::TopP(value),
            Self::TopK(value) => TextRequestComponent::TopK(value),
            Self::Stop(value) => TextRequestComponent::Stop(value.map_text(&mut convert)),
            Self::ResponseFormat(value) => {
                TextRequestComponent::ResponseFormat(value.map_text(&mut convert))
            }
            Self::Provider(value) => TextRequestComponent::Provider(value),
            Self::Stream(value) => TextRequestComponent::Stream(value),
            Self::StreamOptions(value) => TextRequestComponent::StreamOptions(value),
            Self::Store(value) => TextRequestComponent::Store(value),
            Self::Include(value) => TextRequestComponent::Include(value.map_text(&mut convert)),
            Self::AnthropicCacheControl(value) => {
                TextRequestComponent::AnthropicCacheControl(value)
            }
            Self::Setting(value) => TextRequestComponent::Setting(value.map_text(&mut convert)),
            Self::Omitted => TextRequestComponent::Omitted,
            Self::ConversationId(value) => TextRequestComponent::ConversationId(convert(value)),
            Self::PreviousCompletionId(value) => {
                TextRequestComponent::PreviousCompletionId(convert(value))
            }
            Self::PreviousResponseId(value) => {
                TextRequestComponent::PreviousResponseId(convert(value))
            }
        }
    }
}

impl<S: Into<String>> TextRequestComponent<S> {
    pub fn into_owned(self) -> TextRequestComponent {
        self.map_text(Into::into)
    }
}
