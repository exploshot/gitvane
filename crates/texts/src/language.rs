use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    German,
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
