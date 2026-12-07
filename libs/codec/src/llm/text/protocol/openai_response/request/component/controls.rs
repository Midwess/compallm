use crate::json::JsonView;
use serde::Deserialize;

#[derive(Deserialize)]
pub(in crate::llm::text::protocol::openai_response::request) struct ConversationInput<'a> {
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::text")]
    pub id: &'a str,
}

#[derive(Deserialize)]
#[serde(transparent)]
pub(in crate::llm::text::protocol::openai_response::request) struct IncludeInput<'a>(
    #[serde(borrow, deserialize_with = "IncludeInput::read_include")] pub JsonView<&'a str>,
);

impl IncludeInput<'_> {
    fn read_include<'de, D: serde::Deserializer<'de>>(
        de: D,
    ) -> Result<JsonView<&'de str>, D::Error> {
        let view = JsonView::deserialize_array(de)?;
        if !Self::is_include_array(view) {
            return Err(serde::de::Error::custom("include must be a string array"));
        }
        Ok(view)
    }

    pub(in crate::llm::text::protocol::openai_response::request) fn is_include_array(
        view: JsonView<&str>,
    ) -> bool {
        view.items()
            .is_some_and(|mut items| items.all(|item| item.as_ref().starts_with('"')))
    }
}
