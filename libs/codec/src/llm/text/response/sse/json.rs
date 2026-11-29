use crate::decoder::DecoderStatus;
use crate::json::{JsonContainer, JsonDecodeError, JsonDecoder, JsonToken};
use serde::{Deserialize, Serialize};

pub(in crate::llm::text) enum Rule {
    Value(&'static str),
    Object(&'static str, &'static [Rule]),
}

impl Rule {
    fn key(&self) -> &'static str {
        match self {
            Self::Value(key) | Self::Object(key, _) => key,
        }
    }
}

#[derive(Clone, Copy)]
struct Object {
    rules: &'static [Rule],
    has_field: bool,
}

pub(in crate::llm::text) struct EventJson {
    json: JsonContainer,
    retained: Vec<u8>,
    objects: [Object; 4],
    depth: usize,
    skip_depth: usize,
    pending: bool,
    ready: bool,
}

impl EventJson {
    pub(in crate::llm::text) fn new(rules: &'static [Rule]) -> Self {
        Self {
            json: JsonContainer::new(JsonDecoder::new()),
            retained: Vec::with_capacity(4096),
            objects: [Object {
                rules,
                has_field: false,
            }; 4],
            depth: 0,
            skip_depth: 0,
            pending: false,
            ready: false,
        }
    }

    pub(in crate::llm::text) fn push(&mut self, input: &[u8]) -> Result<(), JsonDecodeError> {
        if std::mem::take(&mut self.ready) {
            self.json.restart_document();
            self.retained.clear();
        }
        self.read(input, false)
    }

    pub(in crate::llm::text) fn seal(&mut self) -> Result<(), JsonDecodeError> {
        self.read(&[], true)?;
        self.json.advance_document(&self.retained)?;
        self.ready = true;
        Ok(())
    }

    pub(in crate::llm::text) fn prepare(&mut self, source: &[u8]) -> Result<(), JsonDecodeError> {
        self.json.advance_document(source)?;
        self.ready = true;
        Ok(())
    }

    pub(in crate::llm::text) fn deserialize<'a, T: Deserialize<'a>>(
        &'a self,
        source: Option<&'a [u8]>,
    ) -> Result<T, JsonDecodeError> {
        self.json
            .deserialize_current(source.unwrap_or(&self.retained))
    }

    fn read(&mut self, mut input: &[u8], eof: bool) -> Result<(), JsonDecodeError> {
        use JsonToken as T;
        loop {
            let source = input;
            if self.pending {
                match self.json.advance_value(&mut input, eof)? {
                    DecoderStatus::NeedInput => return Ok(()),
                    DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                    DecoderStatus::Component(()) => {
                        let value = self.json.view_current(source)?;
                        self.retained.extend_from_slice(value.as_ref().as_bytes());
                        self.pending = false;
                        continue;
                    }
                }
            }
            match self.json.advance(&mut input, eof)? {
                DecoderStatus::NeedInput => return Ok(()),
                DecoderStatus::Finished if self.depth == 0 && !self.retained.is_empty() => {
                    return Ok(());
                }
                DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                DecoderStatus::Component(()) => {}
            }
            let token = self.json.current(source)?;
            if self.skip_depth != 0 {
                match token {
                    T::ObjectStart(_) | T::ArrayStart(_) => self.skip_depth += 1,
                    T::ObjectEnd | T::ArrayEnd => self.skip_depth -= 1,
                    _ => {}
                }
                continue;
            }
            if self.depth == 0 {
                if !self.retained.is_empty() || !matches!(token, T::ObjectStart(None)) {
                    return Err(JsonDecodeError::InvalidToken);
                }
                self.objects[0].has_field = false;
                self.depth = 1;
                self.retained.push(b'{');
                continue;
            }
            if matches!(token, T::ObjectEnd) {
                self.retained.push(b'}');
                self.depth -= 1;
                continue;
            }
            let object = &mut self.objects[self.depth - 1];
            let rule = token
                .key()
                .and_then(|key| object.rules.iter().find(|rule| rule.key() == key));
            let Some(rule) = rule else {
                if matches!(token, T::ObjectStart(_) | T::ArrayStart(_)) {
                    self.skip_depth = 1;
                }
                continue;
            };
            if std::mem::replace(&mut object.has_field, true) {
                self.retained.push(b',');
            }
            Self::write(&mut self.retained, rule.key())?;
            self.retained.push(b':');
            match token {
                T::ObjectStart(_) if let Rule::Object(_, rules) = rule => {
                    *self
                        .objects
                        .get_mut(self.depth)
                        .ok_or(JsonDecodeError::InvalidToken)? = Object {
                        rules,
                        has_field: false,
                    };
                    self.depth += 1;
                    self.retained.push(b'{');
                }
                T::ObjectStart(_) | T::ArrayStart(_) if matches!(rule, Rule::Value(_)) => {
                    self.json.enter_value()?;
                    self.pending = true;
                }
                T::ValueNull(_) => self.retained.extend_from_slice(b"null"),
                T::ValueString(_, value) => Self::write(&mut self.retained, value)?,
                T::ValueBoolean(_, value) => Self::write(&mut self.retained, &value)?,
                T::ValueNumber(_, value) => Self::write(&mut self.retained, &value)?,
                _ => return Err(JsonDecodeError::InvalidToken),
            }
        }
    }

    fn write(
        output: &mut Vec<u8>,
        value: &(impl Serialize + ?Sized),
    ) -> Result<(), JsonDecodeError> {
        serde_json::to_writer(output, value).map_err(JsonDecodeError::Deserialize)
    }
}
