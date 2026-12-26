mod cache;
mod credential;
mod store;

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use credential::Credential;

const STORE_NAME: &str = "store";
const CACHE_NAME: &str = "cache";
const OPTION_PREFIX: &[u8; 2] = b"--";
const WORD_END: u8 = 0;

type Options = Vec<(&'static str, OsString)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Native {
    Store,
    Cache,
}

pub(crate) fn recognised(helper: &str) -> Option<(Native, &str)> {
    [(Native::Store, STORE_NAME), (Native::Cache, CACHE_NAME)].into_iter().find_map(
        |(native, name)| {
            let line = helper.strip_prefix(name)?;
            (line.is_empty() || line.starts_with(char::is_whitespace)).then_some((native, line))
        },
    )
}

impl Native {
    pub(crate) fn run(
        self,
        words: &[u8],
        repository: &Path,
        action: &str,
        input: &[u8],
        timeout: Option<Duration>,
        cancelled: &AtomicBool,
    ) -> io::Result<Vec<u8>> {
        let credential = Credential::parse(input).ok_or(ErrorKind::InvalidInput)?;
        let known = match self {
            Self::Store => store::OPTIONS,
            Self::Cache => cache::OPTIONS,
        };
        let options = options(words, action, known).ok_or(ErrorKind::InvalidInput)?;
        match self {
            Self::Store => {
                let patience = store::Patience::new(timeout, store::LOCK_WAIT, cancelled);
                store::run(options, repository, action, &credential, &patience)
            }
            Self::Cache => {
                let patience = store::Patience::new(timeout, cache::ANSWER_WAIT, cancelled);
                cache::run(options, action, input, credential, &patience)
            }
        }
    }
}

fn options(words: &[u8], action: &str, known: &[&'static str]) -> Option<Options> {
    let mut words = words.strip_suffix(&[WORD_END])?.split(|byte| *byte == WORD_END);
    let mut options = Vec::new();
    loop {
        let word = words.next()?;
        if word == action.as_bytes() {
            return words.next().is_none().then_some(options);
        }
        let mut parts = word.strip_prefix(OPTION_PREFIX)?.splitn(2, |byte| *byte == b'=');
        let name = parts.next().filter(|name| !name.is_empty())?;
        let option = known.iter().find(|option| option.as_bytes().starts_with(name))?;
        let value = parts.next().or_else(|| words.next())?;
        options.push((*option, OsString::from_vec(value.to_vec())));
    }
}
