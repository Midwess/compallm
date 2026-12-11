use std::fmt::Write;
use std::ops::Range;

const LOCAL_PREFIX: &str = "gemini-local:";

#[derive(Clone, Debug, Default)]
struct Entry {
    id: Range<usize>,
    name: Range<usize>,
    consumed: bool,
}

#[derive(Debug)]
pub(in crate::llm::text::protocol::gemini::request) struct Calls {
    text: String,
    entries: Vec<Entry>,
}

impl Default for Calls {
    fn default() -> Self {
        let mut text = "\0".repeat(4096);
        text.clear();
        let mut entries = vec![Entry::default(); 16];
        entries.clear();
        Self { text, entries }
    }
}

impl Calls {
    pub fn register(&mut self, id: Option<&str>, name: &str) -> Result<usize, &'static str> {
        if name.is_empty()
            || id.is_some_and(|id| {
                id.is_empty()
                    || self
                        .entries
                        .iter()
                        .any(|entry| &self.text[entry.id.clone()] == id)
            })
        {
            return Err("invalid or duplicate Gemini call ID");
        }
        let index = self.entries.len();
        let start = self.text.len();
        if let Some(id) = id {
            self.text.push_str(id);
        } else {
            write!(self.text, "{LOCAL_PREFIX}{index}")
                .map_err(|_| "cannot assign Gemini call ID")?;
        }
        let end = self.text.len();
        self.text.push_str(name);
        self.entries.push(Entry {
            id: start..end,
            name: end..self.text.len(),
            consumed: false,
        });
        Ok(index)
    }

    pub fn id(&self, index: usize) -> &str {
        &self.text[self.entries[index].id.clone()]
    }

    pub fn result(&mut self, id: Option<&str>, name: &str) -> Result<&str, &'static str> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| {
                !entry.consumed
                    && &self.text[entry.name.clone()] == name
                    && id.is_none_or(|id| &self.text[entry.id.clone()] == id)
            })
            .ok_or("unmatched Gemini tool result")?;
        entry.consumed = true;
        Ok(&self.text[entry.id.clone()])
    }

    pub fn resolve(&self, id: &str) -> Result<(usize, &str, Option<&str>), &'static str> {
        let (index, entry) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, entry)| !entry.consumed && &self.text[entry.id.clone()] == id)
            .ok_or("unmatched Gemini tool result")?;
        let name = &self.text[entry.name.clone()];
        let native = Calls::native_id(&self.text[entry.id.clone()]);
        if native.is_none()
            && self.entries[..index]
                .iter()
                .any(|entry| !entry.consumed && &self.text[entry.name.clone()] == name)
        {
            return Err("out-of-order Gemini result for repeated tool name");
        }
        Ok((index, name, native))
    }

    pub fn consume(&mut self, index: usize) {
        self.entries[index].consumed = true;
    }

    pub(in crate::llm::text::protocol::gemini::request) fn native_id(id: &str) -> Option<&str> {
        (!id.starts_with(LOCAL_PREFIX) && !id.is_empty()).then_some(id)
    }
}
