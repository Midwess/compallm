use crate::json::JsonView;
use crate::llm::text::component::{Content, Message, ResponseChoice, ResponseMessage};
use crate::llm::text::protocol::copenai::request::MessageWire;
use serde::{Deserialize, Serialize, Serializer};

type Choice<S> = ResponseChoice<ResponseMessage<S>, S>;

#[derive(Serialize)]
#[serde(bound(serialize = "S: Serialize + AsRef<str>"))]
pub(in crate::llm::text::protocol::copenai::response::text) struct ChoiceOutput<'a, S> {
    index: u32,
    #[serde(rename = "message", serialize_with = "serialize_message")]
    output: &'a ResponseMessage<S>,
    finish_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_finish_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logprobs: Option<&'a JsonView<S>>,
}

impl<'a, S: Serialize + AsRef<str>> ChoiceOutput<'a, S> {
    pub(in crate::llm::text::protocol::copenai::response::text) fn new(
        choice: &'a Choice<S>,
        finish: Option<&'a str>,
        native: Option<&'a str>,
    ) -> Self {
        Self {
            index: choice.index,
            output: &choice.output,
            finish_reason: finish.or_else(|| choice.finish_reason.as_ref().map(AsRef::as_ref)),
            native_finish_reason: native
                .or_else(|| choice.native_finish_reason.as_ref().map(AsRef::as_ref)),
            logprobs: choice.logprobs.as_ref(),
        }
    }
}
#[derive(Serialize)]
#[serde(remote = "ResponseMessage")]
struct ResponseMessageWire<S: Serialize + AsRef<str>> {
    #[serde(flatten, with = "MessageWire")]
    message: Message<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotations: Option<JsonView<S>>,
}

fn serialize_message<S: Serialize + AsRef<str>, T: Serializer>(
    value: &&ResponseMessage<S>,
    serializer: T,
) -> Result<T::Ok, T::Error> {
    let grounding = &value.gemini_grounding;
    let Some(grounding) = grounding
        .grounding_metadata
        .as_ref()
        .filter(|_| grounding.single_text_part)
    else {
        return ResponseMessageWire::serialize(value, serializer);
    };
    let Some(Content::Text(text)) = &value.message.content else {
        return ResponseMessageWire::serialize(value, serializer);
    };
    if value.annotations.is_some() {
        return ResponseMessageWire::serialize(value, serializer);
    }
    let Ok(grounding) = serde_json::from_str::<Grounding<'_>>(grounding.as_ref()) else {
        return ResponseMessageWire::serialize(value, serializer);
    };
    let annotations: Vec<_> = grounding.annotations(text.as_ref()).collect();
    if annotations.is_empty() {
        return ResponseMessageWire::serialize(value, serializer);
    }
    #[derive(Serialize)]
    #[serde(bound(serialize = "S: Serialize + AsRef<str>"))]
    struct AnnotatedMessage<'a, S: Serialize + AsRef<str>> {
        #[serde(flatten, with = "ResponseMessageWire")]
        message: &'a ResponseMessage<S>,
        annotations: &'a [Annotation<'a>],
    }
    AnnotatedMessage {
        message: value,
        annotations: &annotations,
    }
    .serialize(serializer)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grounding<'a> {
    #[serde(default, borrow)]
    grounding_chunks: Vec<Chunk<'a>>,
    #[serde(default, borrow)]
    grounding_supports: Vec<Support<'a>>,
}

#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(borrow)]
    web: Option<Web<'a>>,
}

#[derive(Deserialize)]
struct Web<'a> {
    #[serde(borrow)]
    uri: std::borrow::Cow<'a, str>,
    #[serde(default, borrow)]
    title: std::borrow::Cow<'a, str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Support<'a> {
    #[serde(borrow)]
    segment: Option<Segment<'a>>,
    #[serde(default)]
    grounding_chunk_indices: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Segment<'a> {
    part_index: Option<usize>,
    start_index: Option<usize>,
    end_index: Option<usize>,
    #[serde(borrow)]
    text: Option<std::borrow::Cow<'a, str>>,
}

#[derive(Serialize)]
struct Annotation<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    url_citation: Citation<'a>,
}

#[derive(Serialize)]
struct Citation<'a> {
    start_index: usize,
    end_index: usize,
    url: &'a str,
    title: &'a str,
}

impl Grounding<'_> {
    fn annotations<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Annotation<'a>> {
        self.grounding_supports
            .iter()
            .filter_map(move |support| {
                let segment = support.segment.as_ref()?;
                if segment.part_index.unwrap_or(0) != 0 {
                    return None;
                }
                let start = segment.start_index.unwrap_or(0);
                let end = segment.end_index?;
                let cited = text.get(start..end)?;
                if cited.is_empty() || segment.text.as_deref().is_some_and(|value| value != cited) {
                    return None;
                }
                let start_index = text.get(..start)?.chars().count();
                let end_index = start_index + cited.chars().count();
                Some((support, start_index, end_index))
            })
            .flat_map(move |(support, start_index, end_index)| {
                support
                    .grounding_chunk_indices
                    .iter()
                    .filter_map(move |&index| {
                        let web = self.grounding_chunks.get(index)?.web.as_ref()?;
                        if web.uri.is_empty() {
                            return None;
                        }
                        Some(Annotation {
                            kind: "url_citation",
                            url_citation: Citation {
                                start_index,
                                end_index,
                                url: &web.uri,
                                title: &web.title,
                            },
                        })
                    })
            })
    }
}
