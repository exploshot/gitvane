use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    German,
}

impl Language {
    const COUNT: usize = Self::German as usize + 1;

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::German => "de",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Language::English as u8);

pub fn language() -> Language {
    if CURRENT.load(Ordering::Relaxed) == Language::German as u8 {
        Language::German
    } else {
        Language::English
    }
}

pub fn set_language(language: Language) {
    CURRENT.store(language as u8, Ordering::Relaxed);
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    pub key: &'static str,
    pub english: &'static str,
    pub german: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Text(&'static Entry);

impl Text {
    pub const fn new(entry: &'static Entry) -> Self {
        Self(entry)
    }

    pub fn as_str(&self) -> &'static str {
        match language() {
            Language::English => self.0.english,
            Language::German => self.0.german,
        }
    }

    pub fn english(&self) -> &'static str {
        self.0.english
    }

    pub fn to_owned(self) -> String {
        self.as_str().into()
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for Text {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

impl From<Text> for String {
    fn from(text: Text) -> Self {
        text.to_owned()
    }
}

#[cfg(feature = "gpui")]
impl From<Text> for gpui::SharedString {
    fn from(text: Text) -> Self {
        Self::new_static(text.as_str())
    }
}

#[cfg(feature = "gpui")]
impl gpui::IntoElement for Text {
    type Element = &'static str;

    fn into_element(self) -> Self::Element {
        self.as_str()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Caption {
    Key(Text),
    Plain(&'static str),
}

impl Caption {
    pub fn english(&self) -> &'static str {
        match self {
            Self::Key(text) => text.english(),
            Self::Plain(plain) => plain,
        }
    }

    pub fn to_owned(self) -> String {
        self.as_str().into()
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Key(text) => text.as_str(),
            Self::Plain(plain) => plain,
        }
    }
}

impl Deref for Caption {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Caption {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for Caption {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

impl From<Text> for Caption {
    fn from(text: Text) -> Self {
        Self::Key(text)
    }
}

impl From<&'static str> for Caption {
    fn from(plain: &'static str) -> Self {
        Self::Plain(plain)
    }
}

impl From<Caption> for String {
    fn from(caption: Caption) -> Self {
        caption.as_str().into()
    }
}

#[cfg(feature = "gpui")]
impl From<Caption> for gpui::SharedString {
    fn from(caption: Caption) -> Self {
        Self::new_static(caption.as_str())
    }
}

#[cfg(feature = "gpui")]
impl gpui::IntoElement for Caption {
    type Element = &'static str;

    fn into_element(self) -> Self::Element {
        self.as_str()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Label {
    Key(Text),
    Plain(Arc<str>),
    Sentence(Sentence),
}

impl Label {
    pub fn sentence(write: impl Fn() -> String + Send + Sync + 'static) -> Self {
        Self::Sentence(Sentence { write: Arc::new(write), written: Arc::default() })
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Key(text) => text.as_str(),
            Self::Plain(plain) => plain,
            Self::Sentence(sentence) => sentence.as_str(),
        }
    }
}

#[derive(Clone)]
pub struct Sentence {
    write: Arc<dyn Fn() -> String + Send + Sync>,
    written: Arc<[OnceLock<String>; Language::COUNT]>,
}

impl Sentence {
    fn as_str(&self) -> &str {
        self.written[language() as usize].get_or_init(|| (self.write)())
    }
}

impl fmt::Debug for Sentence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), formatter)
    }
}

impl PartialEq for Sentence {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Sentence {}

impl Hash for Sentence {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl Deref for Label {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Label {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for Label {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

impl From<Text> for Label {
    fn from(text: Text) -> Self {
        Self::Key(text)
    }
}

impl From<&str> for Label {
    fn from(plain: &str) -> Self {
        Self::Plain(plain.into())
    }
}

impl From<&String> for Label {
    fn from(plain: &String) -> Self {
        Self::Plain(plain.as_str().into())
    }
}

impl From<String> for Label {
    fn from(plain: String) -> Self {
        Self::Plain(plain.into())
    }
}

impl From<Arc<str>> for Label {
    fn from(plain: Arc<str>) -> Self {
        Self::Plain(plain)
    }
}

impl From<&Arc<str>> for Label {
    fn from(plain: &Arc<str>) -> Self {
        Self::Plain(Arc::clone(plain))
    }
}

impl From<Box<str>> for Label {
    fn from(plain: Box<str>) -> Self {
        Self::Plain(plain.into())
    }
}

impl From<Cow<'_, str>> for Label {
    fn from(plain: Cow<'_, str>) -> Self {
        Self::Plain(plain.into())
    }
}

impl From<Caption> for Label {
    fn from(caption: Caption) -> Self {
        match caption {
            Caption::Key(text) => Self::Key(text),
            Caption::Plain(plain) => Self::from(plain),
        }
    }
}

#[cfg(feature = "gpui")]
impl From<gpui::SharedString> for Label {
    fn from(plain: gpui::SharedString) -> Self {
        Self::from(plain.as_str())
    }
}

#[cfg(feature = "gpui")]
impl From<&gpui::SharedString> for Label {
    fn from(plain: &gpui::SharedString) -> Self {
        Self::from(plain.as_str())
    }
}

#[cfg(feature = "gpui")]
impl From<Label> for gpui::SharedString {
    fn from(label: Label) -> Self {
        match label {
            Label::Key(text) => text.into(),
            Label::Plain(plain) => Self::new(plain),
            Label::Sentence(sentence) => Self::from(sentence.as_str().to_owned()),
        }
    }
}

#[cfg(feature = "gpui")]
impl gpui::IntoElement for Label {
    type Element = <gpui::SharedString as gpui::IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        gpui::SharedString::from(self).into_element()
    }
}

macro_rules! compares_with_str {
    ($($kind:ty),+) => {$(
        impl PartialEq<str> for $kind {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $kind {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }

        impl PartialEq<String> for $kind {
            fn eq(&self, other: &String) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<$kind> for str {
            fn eq(&self, other: &$kind) -> bool {
                self == other.as_str()
            }
        }

        impl PartialEq<$kind> for &str {
            fn eq(&self, other: &$kind) -> bool {
                *self == other.as_str()
            }
        }

        impl PartialEq<$kind> for String {
            fn eq(&self, other: &$kind) -> bool {
                self == other.as_str()
            }
        }
    )+};
}

compares_with_str!(Text, Caption, Label);

pub trait Number: fmt::Display + Copy {
    fn is_one(self) -> bool;
}

macro_rules! number {
    ($($kind:ty),+) => {$(
        impl Number for $kind {
            fn is_one(self) -> bool {
                self == 1
            }
        }
    )+};
}

number!(i32, i64, u32, u64, usize);
