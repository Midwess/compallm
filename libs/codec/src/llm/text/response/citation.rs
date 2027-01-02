use super::grounding::Grounding;
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{
    CitationFormat, Content, GeminiGrounding, ObjectMessage, ResponseMessage, TextDelta,
};
use serde::{Deserialize, Serialize};

/// A source that supports a range of the response text, counted in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::llm::text) struct Citation {
    pub start: usize,
    pub end: usize,
    pub url: String,
    pub title: String,
}

#[derive(Serialize)]
struct Position<'a> {
    start_index: usize,
    end_index: usize,
    url: &'a str,
    title: &'a str,
}

impl Citation {
    fn position(&self, offset: usize) -> Position<'_> {
        Position {
            start_index: self.start.saturating_sub(offset),
            end_index: self.end.saturating_sub(offset),
            url: &self.url,
            title: &self.title,
        }
    }

    /// Writes the array that Chat Completions uses, or nothing without citations.
    pub(in crate::llm::text) fn chat_annotations(
        citations: &[Self],
    ) -> Result<Option<String>, EncoderError> {
        #[derive(Serialize)]
        struct Annotation<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            url_citation: Position<'a>,
        }
        if citations.is_empty() {
            return Ok(None);
        }
        let annotations: Vec<_> = citations
            .iter()
            .map(|citation| Annotation {
                kind: "url_citation",
                url_citation: citation.position(0),
            })
            .collect();
        serde_json::to_string(&annotations)
            .map(Some)
            .map_err(|_| EncoderError::InvalidState)
    }

    /// Writes one Responses annotation for a text part that starts at `offset`.
    pub(in crate::llm::text) fn responses_annotation(
        &self,
        offset: usize,
    ) -> Result<String, EncoderError> {
        #[derive(Serialize)]
        struct Annotation<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            #[serde(flatten)]
            position: Position<'a>,
        }
        serde_json::to_string(&Annotation {
            kind: "url_citation",
            position: self.position(offset),
        })
        .map_err(|_| EncoderError::InvalidState)
    }
}

/// A URL source in the Anthropic, Responses, or nested Chat form.
#[derive(Deserialize)]
struct UrlCitation {
    #[serde(rename = "type")]
    kind: String,
    url: Option<String>,
    title: Option<String>,
    start_index: Option<usize>,
    end_index: Option<usize>,
    url_citation: Option<NestedCitation>,
}

#[derive(Deserialize)]
struct NestedCitation {
    url: String,
    title: Option<String>,
    #[serde(default)]
    start_index: usize,
    #[serde(default)]
    end_index: usize,
}

impl UrlCitation {
    fn parse(view: JsonView<&str>) -> Option<Self> {
        serde_json::from_str(view.as_str()).ok()
    }

    /// Returns the URL and title of a source that covers its whole text block.
    fn into_source(self) -> Option<(String, String)> {
        Some((
            self.url.filter(|url| !url.is_empty())?,
            self.title.unwrap_or_default(),
        ))
    }

    /// Returns a source with offsets from the start of its text part.
    fn into_citation(self, offset: usize) -> Option<Citation> {
        if self.kind != "url_citation" {
            return None;
        }
        let nested = match self.url_citation {
            Some(nested) => nested,
            None => NestedCitation {
                url: self.url?,
                title: self.title,
                start_index: self.start_index?,
                end_index: self.end_index?,
            },
        };
        Some(Citation {
            start: offset + nested.start_index,
            end: offset + nested.end_index,
            url: nested.url,
            title: nested.title.unwrap_or_default(),
        })
    }
}

fn read_array(view: JsonView<&str>, offset: usize) -> impl Iterator<Item = Citation> {
    view.items()
        .into_iter()
        .flatten()
        .filter_map(move |value| UrlCitation::parse(value)?.into_citation(offset))
}

fn read_grounding<S: AsRef<str>>(
    grounding: Option<&GeminiGrounding<S>>,
    content: &Option<Content<S>>,
) -> Vec<Citation> {
    let Some(grounding) = grounding else {
        return Vec::new();
    };
    grounding
        .grounding_metadata
        .as_ref()
        .and_then(|view| serde_json::from_str::<Grounding<'_>>(view.as_ref()).ok())
        .map_or_else(Vec::new, |value| {
            value
                .citations(content, &grounding.text_part_indices)
                .collect()
        })
}

impl<S: AsRef<str>> ResponseMessage<S> {
    /// Returns the URL citations of a complete message.
    pub(in crate::llm::text) fn citations(&self) -> Vec<Citation> {
        let mut citations = Vec::new();
        let parts = match &self.message.content {
            Some(Content::Object(part)) => std::slice::from_ref(part),
            Some(Content::Array(parts)) => parts,
            _ => &[],
        };
        let mut start = 0;
        for part in parts {
            let length = part.output_text().map_or(0, |text| text.chars().count());
            if let Some((format, sources)) = part.sources() {
                match format {
                    CitationFormat::OpenAIResponses => {
                        citations.extend(read_array(sources, start));
                    }
                    CitationFormat::Anthropic if length != 0 => citations.extend(
                        sources
                            .items()
                            .into_iter()
                            .flatten()
                            .filter_map(|value| UrlCitation::parse(value)?.into_source())
                            .map(|(url, title)| Citation {
                                start,
                                end: start + length,
                                url,
                                title,
                            }),
                    ),
                    CitationFormat::Anthropic => {}
                }
            }
            start += length;
        }
        if let Some(annotations) = &self.annotations {
            citations.extend(read_array(annotations.borrowed(), 0));
        }
        citations.extend(read_grounding(
            self.gemini_grounding.as_deref(),
            &self.message.content,
        ));
        citations
    }
}

impl<S: AsRef<str>> ObjectMessage<S> {
    fn sources(&self) -> Option<(CitationFormat, JsonView<&str>)> {
        match self {
            Self::AnnotatedText {
                citations, format, ..
            }
            | Self::ScoredText {
                citations: Some(citations),
                format,
                ..
            } => Some((*format, citations.borrowed())),
            _ => None,
        }
    }
}

/// Places streamed citations in the text of the whole response.
#[derive(Default)]
pub(in crate::llm::text) struct StreamCitations {
    /// The text so far. Gemini reports offsets into all of it.
    text: String,
    position: usize,
    block: Option<u32>,
    block_start: usize,
    /// Anthropic sources, which cover their whole text block.
    sources: Vec<(String, String)>,
    /// Gemini repeats its sources in later chunks.
    grounded: Vec<Citation>,
}

impl StreamCitations {
    /// Returns the citations of a text block that ends before `delta`.
    pub(in crate::llm::text) fn before<S: AsRef<str>>(
        &mut self,
        delta: &TextDelta<S>,
    ) -> Vec<Citation> {
        let in_text = delta.content.is_some() || delta.citation.is_some();
        let leaves = if in_text {
            delta.content_index != self.block
        } else {
            delta.tool_calls.is_some() || delta.reasoning_details.is_some()
        };
        if leaves {
            self.close(delta.content_index)
        } else {
            Vec::new()
        }
    }

    /// Returns the citations of the last text block.
    pub(in crate::llm::text) fn last(&mut self) -> Vec<Citation> {
        self.close(None)
    }

    fn close(&mut self, next: Option<u32>) -> Vec<Citation> {
        let (start, end) = (self.block_start, self.position);
        self.block = next;
        self.block_start = end;
        std::mem::take(&mut self.sources)
            .into_iter()
            .filter(|_| start != end)
            .map(|(url, title)| Citation {
                start,
                end,
                url,
                title,
            })
            .collect()
    }

    /// Adds the text and sources of `delta`, and returns the citations it completes.
    pub(in crate::llm::text) fn add<S: AsRef<str>>(
        &mut self,
        delta: &TextDelta<S>,
    ) -> Result<Vec<Citation>, EncoderError> {
        let mut citations = Vec::new();
        if let Some(citation) = &delta.citation
            && let Some(source) = UrlCitation::parse(citation.value.borrowed())
        {
            match citation.format {
                CitationFormat::Anthropic => self.sources.extend(source.into_source()),
                CitationFormat::OpenAIResponses => {
                    citations.extend(source.into_citation(self.block_start));
                }
            }
        }
        if let Some(annotations) = &delta.annotations {
            citations.extend(read_array(annotations.borrowed(), 0));
        }
        let first = self.text.is_empty();
        let text = delta.text()?;
        self.position += text.chars().count();
        self.text.push_str(&text);
        if let Some(grounding) = delta.gemini_grounding.as_deref()
            && let Some(metadata) = &grounding.grounding_metadata
        {
            let found = if first {
                read_grounding(Some(grounding), &delta.content)
            } else {
                read_grounding(
                    Some(&GeminiGrounding {
                        grounding_metadata: Some(metadata.borrowed()),
                        ..Default::default()
                    }),
                    &Some(Content::Text(self.text.as_str())),
                )
            };
            for citation in found {
                if !self.grounded.contains(&citation) {
                    self.grounded.push(citation.clone());
                    citations.push(citation);
                }
            }
        }
        Ok(citations)
    }
}
