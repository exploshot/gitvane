#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuitAgreement {
    #[default]
    Ask,
    Agreed,
    Ending,
}

impl QuitAgreement {
    pub fn give(&mut self) {
        *self = Self::Agreed;
    }

    pub fn end(&mut self) {
        *self = Self::Ending;
    }

    pub fn withdraw(&mut self) {
        *self = Self::Ask;
    }

    pub fn asks(self) -> bool {
        self == Self::Ask
    }

    pub fn ending(self) -> bool {
        self == Self::Ending
    }
}

impl gpui::Global for QuitAgreement {}
