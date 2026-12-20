use std::ops::{Deref, DerefMut};

#[derive(Default)]
pub struct Revised<T> {
    value: T,
    mutations: u64,
}

impl<T> Revised<T> {
    pub fn mutations(&self) -> u64 {
        self.mutations
    }
}

impl<T> Deref for Revised<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Revised<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.mutations = self.mutations.wrapping_add(1);
        &mut self.value
    }
}
