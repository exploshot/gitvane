#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SettingsEditRejection {
    #[error("no setting is described by this key")]
    UnknownKey,
    #[error("this setting does not belong to the selected scope")]
    WrongScope,
    #[error("no repository is selected for repository settings")]
    NoRepository,
    #[error("the setting has no slot in the stored document")]
    MissingSlot,
    #[error("the stored value does not match the kind of the setting")]
    StoredValueMismatch,
    #[error("the stored value is not a non-negative integer")]
    StoredNumberInvalid,
    #[error("the setting has no stored value")]
    StoredValueMissing,
    #[error("the value does not match the kind of the setting")]
    ValueKindMismatch,
    #[error("the value comes from an included file; change it there")]
    DefinedElsewhere,
    #[error("the value is not a number in the unit of the setting")]
    NumberNotParsable,
    #[error("the value is outside the range of the setting")]
    NumberOutOfRange,
    #[error("the chord is already bound to another shortcut")]
    ChordConflict,
    #[error("the rule is not a relation kind, a source glob and a derived glob")]
    DerivationNotParsable,
    #[error("the value is not a whole number of the unit of the setting")]
    NumberNotWhole,
    #[error("the value is given in a unit this setting cannot take")]
    NumberUnitMismatch,
    #[error("no shortcut is identified by this id")]
    UnknownShortcut,
    #[error("the chord is not a valid key combination")]
    ChordInvalid,
    #[error("the chord is reserved by the operating system")]
    ChordReserved,
}
