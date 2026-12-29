use std::fmt;

use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use shared_errors::{DependencyInsightsRejection, Error, Result};

pub const MAX_NPM_DOCUMENT_BYTES: usize = 4_194_304;
pub const MAX_NPM_DOCUMENT_DEPTH: usize = 64;
pub const MAX_NPM_DOCUMENT_NODES: usize = 100_000;
pub const MAX_NPM_STRING_BYTES: usize = 16_384;
pub const MAX_NPM_YAML_DOCUMENTS: usize = 4;
const BUDGET_EXCEEDED: &str = "document exceeds structural budget";
const INVALID_PATH: &str = "expected a bounded repository-relative file path";
const EXPECTED_OBJECT: &str = "expected an object";
const EXPECTED_STRING: &str = "expected a string";
const DUPLICATE_KEY: &str = "duplicate object key";
const NON_FINITE_NUMBER: &str = "non-finite number";
const TOO_MANY_DOCUMENTS: &str = "YAML stream exceeds the document bound";

#[derive(Clone, Copy)]
pub(crate) struct Document<'a> {
    pub path: &'a str,
    pub lockfile: bool,
}

impl Document<'_> {
    pub fn error(self, detail: impl ToString) -> Error {
        let detail = detail.to_string();
        let reason = if self.lockfile {
            DependencyInsightsRejection::LockfileParseFailed {
                lockfile: self.path.to_owned(),
                detail,
            }
        } else {
            DependencyInsightsRejection::ManifestParseFailed {
                manifest: self.path.to_owned(),
                detail,
            }
        };
        Error::DependencyInsights { reason }
    }

    pub fn validate(self, bytes: &[u8]) -> Result<()> {
        self.validate_path(self.path)?;
        if bytes.len() > MAX_NPM_DOCUMENT_BYTES {
            return Err(self.error(BUDGET_EXCEEDED));
        }
        Ok(())
    }

    pub fn validate_path(self, path: &str) -> Result<()> {
        if !crate::input::validate_dependency_path(path, false) {
            return Err(self.error(INVALID_PATH));
        }
        Ok(())
    }

    pub fn json(self, bytes: &[u8]) -> Result<Value> {
        self.validate(bytes)?;
        let mut remaining = MAX_NPM_DOCUMENT_NODES;
        let mut parser = serde_json::Deserializer::from_slice(bytes);
        let value = Seed { depth: 0, remaining: &mut remaining }
            .deserialize(&mut parser)
            .map_err(|error| self.error(error))?;
        parser.end().map_err(|error| self.error(error))?;
        Ok(value)
    }

    pub fn yaml_documents(self, bytes: &[u8]) -> Result<Vec<Value>> {
        self.validate(bytes)?;
        let mut remaining = MAX_NPM_DOCUMENT_NODES;
        let mut documents = Vec::new();
        for deserializer in serde_yaml::Deserializer::from_slice(bytes) {
            if documents.len() == MAX_NPM_YAML_DOCUMENTS {
                return Err(self.error(TOO_MANY_DOCUMENTS));
            }
            let value = Seed { depth: 0, remaining: &mut remaining }
                .deserialize(deserializer)
                .map_err(|error| self.error(error))?;
            documents.push(value);
        }
        Ok(documents)
    }

    pub fn object(self, value: &Value) -> Result<&Map<String, Value>> {
        value.as_object().ok_or_else(|| self.error(EXPECTED_OBJECT))
    }

    pub fn string(self, value: &Value) -> Result<&str> {
        value.as_str().ok_or_else(|| self.error(EXPECTED_STRING))
    }

    pub fn required<'a>(self, object: &'a Map<String, Value>, key: &str) -> Result<&'a Value> {
        object.get(key).ok_or_else(|| self.error(format!("missing {key}")))
    }

    pub fn optional_string<'a>(
        self,
        object: &'a Map<String, Value>,
        key: &str,
    ) -> Result<Option<&'a str>> {
        object.get(key).map(|value| self.string(value)).transpose()
    }
}

struct Seed<'a> {
    depth: usize,
    remaining: &'a mut usize,
}

impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Value, D::Error> {
        if self.depth > MAX_NPM_DOCUMENT_DEPTH || *self.remaining == 0 {
            return Err(D::Error::custom(BUDGET_EXCEEDED));
        }
        *self.remaining -= 1;
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("bounded JSON-compatible data")
    }

    fn visit_bool<E: serde::de::Error>(self, value: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E: serde::de::Error>(self, value: i64) -> std::result::Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> std::result::Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> std::result::Result<Value, E> {
        Number::from_f64(value).map(Value::Number).ok_or_else(|| E::custom(NON_FINITE_NUMBER))
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> std::result::Result<Value, E> {
        if value.len() > MAX_NPM_STRING_BYTES {
            return Err(E::custom(BUDGET_EXCEEDED));
        }
        Ok(Value::String(value.to_owned()))
    }

    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> std::result::Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) =
            sequence.next_element_seed(Seed { depth: self.depth + 1, remaining: self.remaining })?
        {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> std::result::Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) =
            entries.next_key_seed(Seed { depth: self.depth + 1, remaining: self.remaining })?
        {
            let Value::String(key) = key else {
                return Err(A::Error::custom(EXPECTED_STRING));
            };
            if values.contains_key(&key) {
                return Err(A::Error::custom(DUPLICATE_KEY));
            }
            let value = entries
                .next_value_seed(Seed { depth: self.depth + 1, remaining: self.remaining })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}
