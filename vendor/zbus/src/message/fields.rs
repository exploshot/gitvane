use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error, SeqAccess, Visitor},
    ser::{SerializeSeq, SerializeStruct},
};
use std::{borrow::Cow, num::NonZeroU32};
use zbus_names::{BusName, ErrorName, InterfaceName, MemberName, UniqueName};
use zvariant::{Endian, ObjectPath, Signature, Type, Value, serialized::Format};

use crate::message::{FieldCode, Header, Message, header::PRIMARY_HEADER_SIZE};

const INVALID: u8 = FieldCode::Invalid as u8;
const PATH: u8 = FieldCode::Path as u8;
const INTERFACE: u8 = FieldCode::Interface as u8;
const MEMBER: u8 = FieldCode::Member as u8;
const ERROR_NAME: u8 = FieldCode::ErrorName as u8;
const REPLY_SERIAL: u8 = FieldCode::ReplySerial as u8;
const DESTINATION: u8 = FieldCode::Destination as u8;
const SENDER: u8 = FieldCode::Sender as u8;
const SIGNATURE: u8 = FieldCode::Signature as u8;
const UNIX_FDS: u8 = FieldCode::UnixFDs as u8;
const MAX_DEPTH: u8 = 64;

/// A collection of [`Field`] instances.
///
/// [`Field`]: enum.Field.html
#[derive(Debug, Default, Clone, Type)]
#[zvariant(signature = "a(yv)")]
pub(crate) struct Fields<'f> {
    pub path: Option<ObjectPath<'f>>,
    pub interface: Option<InterfaceName<'f>>,
    pub member: Option<MemberName<'f>>,
    pub error_name: Option<ErrorName<'f>>,
    pub reply_serial: Option<NonZeroU32>,
    pub destination: Option<BusName<'f>>,
    pub sender: Option<UniqueName<'f>>,
    pub signature: Cow<'f, Signature>,
    pub unix_fds: Option<u32>,
}

impl<'f> Fields<'f> {
    /// Create an empty collection of fields.
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the fields of the header in `message`, skipping those with unknown codes.
    pub(crate) fn parse(message: &'f [u8], endian: Endian) -> crate::Result<Self> {
        let mut cursor = Cursor {
            bytes: message,
            at: PRIMARY_HEADER_SIZE,
            endian,
        };
        let len = cursor.u32()? as usize;
        let end = cursor
            .at
            .checked_add(len)
            .ok_or(crate::Error::InvalidField)?;
        cursor.bytes = message.get(..end).ok_or(crate::Error::InvalidField)?;

        let mut fields = Self::new();
        while cursor.at < end {
            cursor.padding(8)?;
            match cursor.byte()? {
                INVALID => return Err(crate::Error::InvalidField),
                code @ PATH..=UNIX_FDS => fields.read_known(code, &mut cursor)?,
                // The variant is in the array of the fields, and in the structure of its field.
                _ => cursor.skip_variant(2)?,
            }
        }

        Ok(fields)
    }

    fn read_known(&mut self, code: u8, cursor: &mut Cursor<'f>) -> crate::Result<()> {
        match (code, cursor.signature()?) {
            (PATH, b"o") => self.path = Some(ObjectPath::try_from(cursor.string()?)?),
            (INTERFACE, b"s") => self.interface = Some(cursor.string()?.try_into()?),
            (MEMBER, b"s") => self.member = Some(cursor.string()?.try_into()?),
            (ERROR_NAME, b"s") => self.error_name = Some(cursor.string()?.try_into()?),
            (REPLY_SERIAL, b"u") => {
                let serial = NonZeroU32::new(cursor.u32()?).ok_or(crate::Error::InvalidField)?;
                self.reply_serial = Some(serial);
            }
            (DESTINATION, b"s") => self.destination = Some(cursor.string()?.try_into()?),
            (SENDER, b"s") => self.sender = Some(cursor.string()?.try_into()?),
            (SIGNATURE, b"g") => {
                let signature = Signature::from_bytes(cursor.signature()?)
                    .map_err(|_| crate::Error::InvalidField)?;
                self.signature = Cow::Owned(signature);
            }
            (UNIX_FDS, b"u") => self.unix_fds = Some(cursor.u32()?),
            _ => return Err(crate::Error::InvalidField),
        }

        Ok(())
    }
}

struct Cursor<'m> {
    bytes: &'m [u8],
    at: usize,
    endian: Endian,
}

impl<'m> Cursor<'m> {
    fn take(&mut self, len: usize) -> crate::Result<&'m [u8]> {
        let end = self.at.checked_add(len).ok_or(crate::Error::InvalidField)?;
        let taken = self
            .bytes
            .get(self.at..end)
            .ok_or(crate::Error::InvalidField)?;
        self.at = end;

        Ok(taken)
    }

    fn byte(&mut self) -> crate::Result<u8> {
        let byte = self.bytes.get(self.at).ok_or(crate::Error::InvalidField)?;
        self.at += 1;

        Ok(*byte)
    }

    fn u32(&mut self) -> crate::Result<u32> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| crate::Error::InvalidField)?;

        Ok(match self.endian {
            Endian::Little => u32::from_le_bytes(bytes),
            Endian::Big => u32::from_be_bytes(bytes),
        })
    }

    fn padding(&mut self, alignment: usize) -> crate::Result<()> {
        let len = self.at.wrapping_neg() % alignment;
        if self.take(len)?.iter().any(|byte| *byte != 0) {
            return Err(crate::Error::InvalidField);
        }

        Ok(())
    }

    fn nul_terminated(&mut self, len: usize) -> crate::Result<&'m [u8]> {
        let bytes = self.take(len)?;
        if self.byte()? != 0 {
            return Err(crate::Error::InvalidField);
        }

        Ok(bytes)
    }

    fn signature(&mut self) -> crate::Result<&'m [u8]> {
        let len = self.byte()?;

        self.nul_terminated(len.into())
    }

    fn string(&mut self) -> crate::Result<&'m str> {
        let len = self.u32()? as usize;

        std::str::from_utf8(self.nul_terminated(len)?).map_err(|_| crate::Error::InvalidField)
    }

    /// Skip a variant in `depth` containers: the signature of its value, then the value.
    fn skip_variant(&mut self, depth: u8) -> crate::Result<()> {
        let bytes = self.signature()?;
        let signature = Signature::from_bytes(bytes).map_err(|_| crate::Error::InvalidField)?;
        if bytes.is_empty() || signature.contains_maybe() {
            return Err(crate::Error::InvalidField);
        }

        self.skip_value(&signature, depth + 1)
    }

    /// Skip a value of the type of `signature`, in `depth` containers, reading no more of it than
    /// its padding and what tells where it ends.
    fn skip_value(&mut self, signature: &Signature, depth: u8) -> crate::Result<()> {
        if depth > MAX_DEPTH {
            return Err(crate::Error::InvalidField);
        }
        let alignment = signature.alignment(Format::DBus);
        self.padding(alignment)?;

        match signature {
            Signature::Str | Signature::ObjectPath => {
                let len = self.u32()? as usize;
                self.nul_terminated(len)?;
            }
            Signature::Signature => {
                self.signature()?;
            }
            Signature::Variant => self.skip_variant(depth)?,
            // The length of an array doesn't count the padding before its first element.
            Signature::Array(element) => {
                let len = self.u32()? as usize;
                self.padding(element.alignment(Format::DBus))?;
                self.take(len)?;
            }
            Signature::Dict { .. } => {
                let len = self.u32()? as usize;
                self.padding(8)?;
                self.take(len)?;
            }
            Signature::Structure(fields) => {
                for field in fields.iter() {
                    self.skip_value(field, depth + 1)?;
                }
            }
            _ => {
                self.take(alignment)?;
            }
        }

        Ok(())
    }
}

impl Serialize for Fields<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(None)?;
        if let Some(path) = &self.path {
            seq.serialize_element(&(FieldCode::Path, Value::from(path)))?;
        }
        if let Some(interface) = &self.interface {
            seq.serialize_element(&(FieldCode::Interface, Value::from(interface.as_str())))?;
        }
        if let Some(member) = &self.member {
            seq.serialize_element(&(FieldCode::Member, Value::from(member.as_str())))?;
        }
        if let Some(error_name) = &self.error_name {
            seq.serialize_element(&(FieldCode::ErrorName, Value::from(error_name.as_str())))?;
        }
        if let Some(reply_serial) = self.reply_serial {
            seq.serialize_element(&(FieldCode::ReplySerial, Value::from(reply_serial.get())))?;
        }
        if let Some(destination) = &self.destination {
            seq.serialize_element(&(FieldCode::Destination, Value::from(destination.as_str())))?;
        }
        if let Some(sender) = &self.sender {
            seq.serialize_element(&(FieldCode::Sender, Value::from(sender.as_str())))?;
        }
        if !matches!(&*self.signature, Signature::Unit) {
            seq.serialize_element(&(FieldCode::Signature, SignatureSerializer(&self.signature)))?;
        }
        if let Some(unix_fds) = self.unix_fds {
            seq.serialize_element(&(FieldCode::UnixFDs, Value::from(unix_fds)))?;
        }
        seq.end()
    }
}

/// Our special serializer for [`Value::Signature`].
///
/// Normally `Value` would use the default serializer for `Signature`, which will include the `()`
/// for strucutures but for body signature, that's what what the D-Bus expects so we do the same as
/// `Value` here, except we serialize signature value as string w/o the `()`.
#[derive(Debug, Type)]
#[zvariant(signature = "v")]
struct SignatureSerializer<'a>(&'a Signature);

impl Serialize for SignatureSerializer<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut structure = serializer.serialize_struct("Variant", 2)?;

        structure.serialize_field("signature", &Signature::Signature)?;

        let signature_str = self.0.to_string_no_parens();
        structure.serialize_field("value", &signature_str)?;

        structure.end()
    }
}

impl<'de: 'f, 'f> Deserialize<'de> for Fields<'f> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_seq(FieldsVisitor)
    }
}

struct FieldsVisitor;

impl<'de> Visitor<'de> for FieldsVisitor {
    type Value = Fields<'de>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("D-Bus message header fields")
    }

    fn visit_seq<V>(self, mut visitor: V) -> Result<Fields<'de>, V::Error>
    where
        V: SeqAccess<'de>,
    {
        let mut fields = Fields::new();
        while let Some((code, value)) = visitor.next_element::<(FieldCode, Value<'de>)>()? {
            match code {
                FieldCode::Path => {
                    fields.path = Some(ObjectPath::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::Interface => {
                    fields.interface =
                        Some(InterfaceName::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::Member => {
                    fields.member = Some(MemberName::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::ErrorName => {
                    fields.error_name = Some(ErrorName::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::ReplySerial => {
                    let value = u32::try_from(value)
                        .map_err(V::Error::custom)
                        .and_then(|v| v.try_into().map_err(V::Error::custom))?;
                    fields.reply_serial = Some(value)
                }
                FieldCode::Destination => {
                    fields.destination = Some(BusName::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::Sender => {
                    fields.sender = Some(UniqueName::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::Signature => {
                    fields.signature =
                        Cow::Owned(Signature::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::UnixFDs => {
                    fields.unix_fds = Some(u32::try_from(value).map_err(V::Error::custom)?)
                }
                FieldCode::Invalid => return Err(V::Error::custom("header field with code 0")),
                FieldCode::Unknown => (),
            }
        }

        Ok(fields)
    }
}

/// A byte range of a field in a Message, used in [`QuickFields`].
///
/// Some invalid encodings (end = 0) are used to indicate "not cached" and "not present".
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FieldPos {
    start: u32,
    end: u32,
}

impl FieldPos {
    pub fn new_not_present() -> Self {
        Self { start: 1, end: 0 }
    }

    pub fn build(msg_buf: &[u8], field_buf: &str) -> Option<Self> {
        let buf_start = msg_buf.as_ptr() as usize;
        let field_start = field_buf.as_ptr() as usize;
        let offset = field_start.checked_sub(buf_start)?;
        if offset <= msg_buf.len() && offset + field_buf.len() <= msg_buf.len() {
            Some(Self {
                start: offset.try_into().ok()?,
                end: (offset + field_buf.len()).try_into().ok()?,
            })
        } else {
            None
        }
    }

    pub fn new<T>(msg_buf: &[u8], field: Option<&T>) -> Self
    where
        T: std::ops::Deref<Target = str>,
    {
        field
            .and_then(|f| Self::build(msg_buf, f.deref()))
            .unwrap_or_else(Self::new_not_present)
    }

    /// Reassemble a previously cached field.
    ///
    /// **NOTE**: The caller must ensure that the `msg_buff` is the same one `build` was called for.
    /// Otherwise, you'll get a panic.
    pub fn read<'m, T>(&self, msg_buf: &'m [u8]) -> Option<T>
    where
        T: TryFrom<&'m str>,
        T::Error: std::fmt::Debug,
    {
        match self {
            Self {
                start: 0..=1,
                end: 0,
            } => None,
            Self { start, end } => {
                let s = std::str::from_utf8(&msg_buf[(*start as usize)..(*end as usize)])
                    .expect("Invalid utf8 when reconstructing string");
                // We already check the fields during the construction of `Self`.
                T::try_from(s)
                    .map(Some)
                    .expect("Invalid field reconstruction")
            }
        }
    }
}

/// A cache of the Message header fields.
#[derive(Debug, Default, Clone)]
pub(crate) struct QuickFields {
    path: FieldPos,
    interface: FieldPos,
    member: FieldPos,
    error_name: FieldPos,
    reply_serial: Option<NonZeroU32>,
    destination: FieldPos,
    sender: FieldPos,
    signature: Signature,
    unix_fds: Option<u32>,
}

impl QuickFields {
    pub fn new(buf: &[u8], header: &Header<'_>) -> Self {
        Self {
            path: FieldPos::new(buf, header.path()),
            interface: FieldPos::new(buf, header.interface()),
            member: FieldPos::new(buf, header.member()),
            error_name: FieldPos::new(buf, header.error_name()),
            reply_serial: header.reply_serial(),
            destination: FieldPos::new(buf, header.destination()),
            sender: FieldPos::new(buf, header.sender()),
            signature: header.signature().clone(),
            unix_fds: header.unix_fds(),
        }
    }

    pub fn path<'m>(&self, msg: &'m Message) -> Option<ObjectPath<'m>> {
        self.path.read(msg.data())
    }

    pub fn interface<'m>(&self, msg: &'m Message) -> Option<InterfaceName<'m>> {
        self.interface.read(msg.data())
    }

    pub fn member<'m>(&self, msg: &'m Message) -> Option<MemberName<'m>> {
        self.member.read(msg.data())
    }

    pub fn error_name<'m>(&self, msg: &'m Message) -> Option<ErrorName<'m>> {
        self.error_name.read(msg.data())
    }

    pub fn reply_serial(&self) -> Option<NonZeroU32> {
        self.reply_serial
    }

    pub fn destination<'m>(&self, msg: &'m Message) -> Option<BusName<'m>> {
        self.destination.read(msg.data())
    }

    pub fn sender<'m>(&self, msg: &'m Message) -> Option<UniqueName<'m>> {
        self.sender.read(msg.data())
    }

    pub fn signature(&self) -> &Signature {
        &self.signature
    }

    pub fn unix_fds(&self) -> Option<u32> {
        self.unix_fds
    }
}
