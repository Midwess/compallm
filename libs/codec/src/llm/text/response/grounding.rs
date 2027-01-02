use super::citation::Citation;
use crate::llm::text::component::{Content, ObjectMessage};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Grounding<'a> {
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

impl Grounding<'_> {
    pub(super) fn citations<'a, S: AsRef<str>>(
        &'a self,
        content: &'a Option<Content<S>>,
        indices: &'a [usize],
    ) -> impl Iterator<Item = Citation> {
        self.grounding_supports
            .iter()
            .filter_map(move |support| {
                let segment = support.segment.as_ref()?;
                let index = segment.part_index.unwrap_or(0);
                let index = if indices.is_empty() {
                    index
                } else {
                    indices.binary_search(&index).ok()?
                };
                let (text, prefix) = match content.as_ref()? {
                    Content::Text(text) if index == 0 => (text.as_ref(), 0),
                    Content::Array(parts) => {
                        let ObjectMessage::Text { text } = parts.get(index)? else {
                            return None;
                        };
                        let prefix = parts[..index]
                            .iter()
                            .filter_map(|part| match part {
                                ObjectMessage::Text { text } => Some(text.as_ref().chars().count()),
                                _ => None,
                            })
                            .sum();
                        (text.as_ref(), prefix)
                    }
                    _ => return None,
                };
                let start = segment.start_index.unwrap_or(0);
                let end = segment.end_index?;
                let cited = text.get(start..end)?;
                if cited.is_empty() || segment.text.as_deref().is_some_and(|value| value != cited) {
                    return None;
                }
                let start_index = prefix + text.get(..start)?.chars().count();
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
                        Some(Citation {
                            start: start_index,
                            end: end_index,
                            url: web.uri.clone().into_owned(),
                            title: web.title.clone().into_owned(),
                        })
                    })
            })
    }
}
