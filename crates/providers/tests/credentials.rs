use git_engine::{GitCredential, SecretBytes};

macro_rules! assert_not_formattable {
    ($kind:ty) => {{
        trait AmbiguousDebug<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousDebug<()> for T {}
        impl<T: ?Sized + std::fmt::Debug> AmbiguousDebug<u8> for T {}
        let _ = <$kind as AmbiguousDebug<_>>::check;
        trait AmbiguousDisplay<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousDisplay<()> for T {}
        impl<T: ?Sized + std::fmt::Display> AmbiguousDisplay<u8> for T {}
        let _ = <$kind as AmbiguousDisplay<_>>::check;
    }};
}

#[test]
fn credential_bearing_types_cannot_format_secrets() {
    assert_not_formattable!(SecretBytes);
    assert_not_formattable!(GitCredential);
}
