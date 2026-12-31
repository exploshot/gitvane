use std::borrow::Cow;
use std::fmt;
use std::io::{self, Write};
use std::marker::PhantomData;

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use shared_errors::Result;

use crate::egress::refused;

const MAX_OBJECT_FIELDS: usize = 256;
const MAX_TOOLS: usize = 4096;
const DECLARED_FUNCTIONS_FIELD: &str = "functionDeclarations";
const LINKED_FILE_FIELDS: [&str; 2] = ["fileData", "file_data"];
const FREE_FORM_FIELDS: [&str; 5] =
    ["args", "response", "tools", "generationConfig", "generation_config"];
const MAX_CONTENT_DEPTH: usize = 16;
const TYPE_FIELD: &str = "type";
const SOURCE_FIELD: &str = "source";
const DATA_FIELD: &str = "data";
const URL_FIELD: &str = "url";
const IMAGE_URL_FIELD: &str = "image_url";
const NESTED_CONTENT_FIELDS: [&str; 2] = ["content", "output"];
const LINKED_CONTENT_FIELDS: [&str; 3] = ["file_id", "file_url", "file_data"];
const WATCHED_PART_FIELDS: [&str; 8] = [
    TYPE_FIELD,
    SOURCE_FIELD,
    IMAGE_URL_FIELD,
    "content",
    "output",
    "file_id",
    "file_url",
    "file_data",
];
const LINKED_ITEM: &str = "item_reference";
const INLINE_URL_PREFIX: &str = "data:image/";
const IMAGE_PART: &str = "image";
const INLINE_SOURCE: &str = "base64";
const TEXT_SOURCE: &str = "text";
const LOCAL_TOOLS: [&str; 10] = [
    "function",
    "custom",
    "namespace",
    "local_shell",
    "apply_patch",
    "tool_search",
    "bash_",
    "text_editor_",
    "memory_",
    "computer_",
];

pub(crate) fn set(value: &RawValue) -> bool {
    !matches!(value.get(), "null" | "false")
}

pub(crate) fn text(value: &RawValue) -> Result<Option<String>> {
    let quoted = value.get().starts_with('"');
    quoted.then(|| serde_json::from_str(value.get()).map_err(|_| refused())).transpose()
}

fn object(value: &RawValue) -> bool {
    value.get().starts_with('{')
}

pub(crate) struct Fields<'a>(Vec<(String, Cow<'a, RawValue>)>);

impl<'a> Fields<'a> {
    pub(crate) fn parse(json: &'a [u8]) -> Result<Self> {
        serde_json::from_slice(json).map_err(|_| refused())
    }

    pub(crate) fn of(value: &'a RawValue) -> Result<Option<Self>> {
        object(value).then(|| Self::parse(value.get().as_bytes())).transpose()
    }

    pub(crate) fn get(&self, name: &str) -> Option<&RawValue> {
        self.0.iter().find(|(field, _)| field == name).map(|(_, value)| &**value)
    }

    pub(crate) fn text(&self, name: &str) -> Result<Option<String>> {
        Ok(self.get(name).map(text).transpose()?.flatten())
    }

    pub(crate) fn remove(&mut self, name: &str) {
        self.0.retain(|(field, _)| field != name);
    }

    pub(crate) fn put(&mut self, name: &str, value: &impl Serialize) -> Result<()> {
        let value = Cow::Owned(to_raw_value(value).map_err(|_| refused())?);
        match self.0.iter_mut().find(|(field, _)| field == name) {
            Some((_, held)) => *held = value,
            None => self.0.push((name.to_owned(), value)),
        }
        Ok(())
    }

    pub(crate) fn keep_local_tools(&mut self, name: &str) -> Result<()> {
        let Some((_, held)) = self.0.iter_mut().find(|(field, _)| field == name) else {
            return Ok(());
        };
        if !held.get().starts_with('[') {
            return Ok(());
        }
        let Tools(tools) = serde_json::from_str(held.get()).map_err(|_| refused())?;
        let mut local = Vec::with_capacity(tools.len());
        for tool in tools {
            if runs_locally(tool)? {
                local.push(tool);
            }
        }
        let local = to_raw_value(&local).map_err(|_| refused())?;
        *held = Cow::Owned(local);
        Ok(())
    }

    pub(crate) fn keep_declared_functions(&mut self, name: &str) -> Result<()> {
        let Some((_, held)) = self.0.iter_mut().find(|(field, _)| field == name) else {
            return Ok(());
        };
        let Tools(tools) = serde_json::from_str(held.get()).map_err(|_| refused())?;
        let mut declared = Vec::with_capacity(tools.len());
        for tool in tools {
            let fields = Fields::of(tool)?.ok_or_else(refused)?;
            if fields.0.iter().all(|(field, _)| field == DECLARED_FUNCTIONS_FIELD) {
                declared.push(tool);
            }
        }
        let declared = to_raw_value(&declared).map_err(|_| refused())?;
        *held = Cow::Owned(declared);
        Ok(())
    }

    pub(crate) fn refuse_linked_files(&self) -> Result<()> {
        self.refuse_linked_files_within(MAX_CONTENT_DEPTH)
    }

    fn refuse_linked_files_within(&self, depth: usize) -> Result<()> {
        for (name, value) in &self.0 {
            if LINKED_FILE_FIELDS.contains(&name.as_str()) {
                return Err(refused());
            }
            if !FREE_FORM_FIELDS.contains(&name.as_str()) {
                refuse_linked_files_in(value, depth)?;
            }
        }
        Ok(())
    }

    pub(crate) fn encoded_len(&self) -> Result<usize> {
        let mut count = ByteCount(0);
        serde_json::to_writer(&mut count, self).map_err(|_| refused())?;
        Ok(count.0)
    }
}

impl Serialize for Fields<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (field, value) in &self.0 {
            map.serialize_entry(field, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Fields<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(FieldsVisitor(PhantomData))
    }
}

struct FieldsVisitor<'a>(PhantomData<&'a ()>);

impl<'de> Visitor<'de> for FieldsVisitor<'de> {
    type Value = Fields<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an object with few distinct fields")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut fields: Vec<(String, Cow<'de, RawValue>)> = Vec::new();
        while let Some(name) = map.next_key::<String>()? {
            if fields.len() == MAX_OBJECT_FIELDS || fields.iter().any(|(held, _)| *held == name) {
                return Err(de::Error::custom("too many or repeated fields"));
            }
            fields.push((name, Cow::Borrowed(map.next_value::<&'de RawValue>()?)));
        }
        Ok(Fields(fields))
    }
}

struct Tools<'a>(Vec<&'a RawValue>);

impl<'de> Deserialize<'de> for Tools<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_seq(ToolsVisitor(PhantomData))
    }
}

struct ToolsVisitor<'a>(PhantomData<&'a ()>);

impl<'de> Visitor<'de> for ToolsVisitor<'de> {
    type Value = Tools<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a short list of tools")
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut tools = Vec::new();
        while let Some(tool) = seq.next_element::<&'de RawValue>()? {
            if tools.len() == MAX_TOOLS {
                return Err(de::Error::custom("too many tools"));
            }
            tools.push(tool);
        }
        Ok(Tools(tools))
    }
}

fn refuse_linked_files_in(value: &RawValue, depth: usize) -> Result<()> {
    let inner = depth.checked_sub(1).ok_or_else(refused)?;
    if let Some(fields) = Fields::of(value)? {
        return fields.refuse_linked_files_within(inner);
    }
    if !value.get().starts_with('[') {
        return Ok(());
    }
    let Tools(items) = serde_json::from_str(value.get()).map_err(|_| refused())?;
    items.into_iter().try_for_each(|item| refuse_linked_files_in(item, inner))
}

fn runs_locally(tool: &RawValue) -> Result<bool> {
    let kind = match Fields::of(tool)? {
        Some(fields) => fields.text(TYPE_FIELD)?,
        None => None,
    };
    Ok(kind.is_none_or(|kind| LOCAL_TOOLS.iter().any(|local| kind.starts_with(local))))
}

#[derive(Default)]
pub(crate) struct Content {
    pub(crate) outside_the_request: bool,
    pub(crate) images: usize,
    pub(crate) picture_bytes: usize,
}

impl Content {
    pub(crate) fn read(&mut self, value: &RawValue) -> Result<()> {
        let mut reader = serde_json::Deserializer::from_str(value.get());
        Walk(self).deserialize(&mut reader).map_err(|_| refused())
    }
}

#[derive(Default)]
struct Part<'a> {
    kind: Option<&'a RawValue>,
    source: Option<&'a RawValue>,
    image_url: Option<&'a RawValue>,
    linked: bool,
}

impl Part<'_> {
    fn count(self, content: &mut Content) -> Result<()> {
        let kind = self.kind.map(text).transpose()?.flatten();
        let source = match self.source {
            Some(source) => Fields::of(source)?,
            None => None,
        };
        let source_kind = match &source {
            Some(source) => source.text(TYPE_FIELD)?,
            None => None,
        };
        let address = match self.image_url {
            Some(image) => match Fields::of(image)? {
                Some(image) => image.text(URL_FIELD)?,
                None => text(image)?,
            },
            None => None,
        };
        let allowed_source = matches!(
            (kind.as_deref(), source_kind.as_deref()),
            (_, None | Some(TEXT_SOURCE)) | (Some(IMAGE_PART), Some(INLINE_SOURCE))
        );
        content.outside_the_request |= kind.as_deref() == Some(LINKED_ITEM)
            || self.linked
            || address.as_ref().is_some_and(|address| !address.starts_with(INLINE_URL_PREFIX))
            || !allowed_source;
        let picture = match (address, source) {
            (Some(address), _) => Some(address),
            (None, Some(source)) if source_kind.as_deref() == Some(INLINE_SOURCE) => {
                source.text(DATA_FIELD)?
            }
            (None, _) => None,
        };
        if let Some(picture) = picture {
            content.images = content.images.saturating_add(1);
            content.picture_bytes = content.picture_bytes.saturating_add(picture.len());
        }
        Ok(())
    }
}

struct Walk<'a>(&'a mut Content);

impl<'de> DeserializeSeed<'de> for Walk<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Walk<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("message content")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        while seq.next_element_seed(Walk(&mut *self.0))?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut part = Part::default();
        let mut seen = [false; WATCHED_PART_FIELDS.len()];
        while let Some(name) = map.next_key::<String>()? {
            let Some(watched) = WATCHED_PART_FIELDS.iter().position(|field| *field == name) else {
                map.next_value::<IgnoredAny>()?;
                continue;
            };
            if std::mem::replace(&mut seen[watched], true) {
                return Err(de::Error::custom("repeated content field"));
            }
            if NESTED_CONTENT_FIELDS.contains(&name.as_str()) {
                map.next_value_seed(Walk(&mut *self.0))?;
                continue;
            }
            let value = map.next_value::<&'de RawValue>()?;
            match name.as_str() {
                TYPE_FIELD => part.kind = Some(value),
                SOURCE_FIELD => part.source = Some(value),
                IMAGE_URL_FIELD => part.image_url = Some(value),
                linked => part.linked |= LINKED_CONTENT_FIELDS.contains(&linked) && set(value),
            }
        }
        part.count(self.0).map_err(de::Error::custom)
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        Ok(())
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        Ok(())
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        Ok(())
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        Ok(())
    }

    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<(), E> {
        Ok(())
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }
}

struct ByteCount(usize);

impl Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
