macro_rules! result_accessors {
    ($mismatch:ident; $( $method:ident => $variant:ident : $payload:ty ),+ $(,)?) => {
        $(
            pub fn $method(self) -> Result<$payload, Error> {
                match self {
                    Self::$variant(value) => Ok(value),
                    _ => Err(Error::Validation { reason: $mismatch.to_string() }),
                }
            }
        )+
    };
}

pub(crate) use result_accessors;
