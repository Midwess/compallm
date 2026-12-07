use std::fmt::Write;
use std::ops::Range;

#[derive(Clone, Debug)]
struct Entry {
    id: Range<usize>,
    name: Range<usize>,
    matched: bool,
}

#[derive(Debug)]
pub(in crate::llm::text::protocol::ollama::request) struct Calls {
    text: String,
    entries: Vec<Entry>,
}

impl Default for Calls {
    fn default() -> Self {
        let mut text = String::from_utf8(vec![0; 4096]).expect("ASCII");
        text.clear();
        let mut entries = vec![
            Entry {
                id: 0..0,
                name: 0..0,
                matched: false
            };
            16
        ];
        entries.clear();
        Self { text, entries }
    }
}

impl Calls {
    pub fn insert(&mut self, id: Option<&str>, name: &str) -> Result<usize, &'static str> {
        if name.is_empty()
            || id.is_some_and(|id| {
                id.is_empty()
                    || self
                        .entries
                        .iter()
                        .any(|entry| &self.text[entry.id.clone()] == id)
            })
        {
            return Err("invalid Ollama tool call identity");
        }
        let index = self.entries.len();
        let start = self.text.len();
        if let Some(id) = id {
            self.text.push_str(id);
        } else {
            write!(self.text, "ollama_call_{index}").map_err(|_| "invalid Ollama call ID")?;
        }
        let end = self.text.len();
        self.text.push_str(name);
        self.entries.push(Entry {
            id: start..end,
            name: end..self.text.len(),
            matched: false,
        });
        Ok(index)
    }

    pub fn id(&self, index: usize) -> &str {
        &self.text[self.entries[index].id.clone()]
    }

    pub fn match_name(&mut self, name: &str) -> Result<&str, &'static str> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| !entry.matched && &self.text[entry.name.clone()] == name)
            .ok_or("unmatched Ollama tool result")?;
        entry.matched = true;
        Ok(&self.text[entry.id.clone()])
    }

    pub fn find_id(&self, id: &str) -> Result<(usize, &str), &'static str> {
        let (index, entry) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, entry)| !entry.matched && &self.text[entry.id.clone()] == id)
            .ok_or("unmatched Ollama tool result")?;
        let name = &self.text[entry.name.clone()];
        if self.entries[..index]
            .iter()
            .any(|entry| !entry.matched && &self.text[entry.name.clone()] == name)
        {
            return Err("out-of-order Ollama result for repeated tool name");
        }
        Ok((index, name))
    }

    pub fn consume(&mut self, index: usize) {
        self.entries[index].matched = true;
    }
}
