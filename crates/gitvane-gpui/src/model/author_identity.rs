use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::SharedString;
use shared_types::Signature;

use crate::copy;
use crate::model::{TooltipCard, initials};
use crate::theme;

const FNV_OFFSET: u32 = 0x811c_9dc5;
const FNV_PRIME: u32 = 0x0100_0193;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorIdentity {
    pub name: String,
    pub email: String,
    pub initials: SharedString,
    pub tint: usize,
}

impl AuthorIdentity {
    pub fn new(name: &str, email: &str) -> Self {
        Self {
            name: name.to_owned(),
            email: email.to_owned(),
            initials: SharedString::from(initials(name)),
            tint: tint_of(email),
        }
    }

    pub fn card(&self) -> TooltipCard {
        TooltipCard::titled(self.name.clone()).row(copy::AUTHOR_CARD_EMAIL, self.email.clone())
    }
}

fn tint_of(email: &str) -> usize {
    let hash = email
        .bytes()
        .fold(FNV_OFFSET, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(FNV_PRIME));
    hash as usize % theme::AVATAR_TINT_COUNT
}

#[derive(Debug, Default)]
pub struct AuthorCache {
    by_email: RefCell<HashMap<String, Vec<Rc<AuthorIdentity>>>>,
}

impl AuthorCache {
    pub fn identify(&self, signature: &Signature) -> Rc<AuthorIdentity> {
        let mut by_email = self.by_email.borrow_mut();
        if let Some(known) = by_email
            .get(&signature.email)
            .and_then(|known| known.iter().find(|author| author.name == signature.name))
        {
            return Rc::clone(known);
        }
        let author = Rc::new(AuthorIdentity::new(&signature.name, &signature.email));
        by_email.entry(signature.email.clone()).or_default().push(Rc::clone(&author));
        author
    }
}
