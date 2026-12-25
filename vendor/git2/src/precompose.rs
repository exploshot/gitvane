use crate::Error;

/// Rewrites a decomposed UTF-8 file name to its precomposed form, as
/// `core.precomposeUnicode` asks for. `None` means the name stays as it is.
#[cfg(target_os = "macos")]
pub fn precompose_unicode(name: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    use std::ptr;

    use libc::{c_char, c_int, c_void, size_t};

    #[repr(C)]
    struct PathIconv {
        map: *mut c_void,
        text: *mut c_char,
        allocated: size_t,
        size: size_t,
    }

    extern "C" {
        fn git_fs_path_iconv_init_precompose(iconv: *mut PathIconv) -> c_int;
        fn git_fs_path_iconv_clear(iconv: *mut PathIconv);
        fn git_fs_path_iconv(
            iconv: *mut PathIconv,
            name: *mut *const c_char,
            length: *mut size_t,
        ) -> c_int;
    }

    if name.is_ascii() {
        return Ok(None);
    }
    crate::init();
    let source = name.as_ptr().cast::<c_char>();
    let mut rewritten = source;
    let mut length: size_t = name.len();
    let mut iconv =
        PathIconv { map: ptr::null_mut(), text: ptr::null_mut(), allocated: 0, size: 0 };
    unsafe {
        let started = git_fs_path_iconv_init_precompose(&mut iconv);
        let converted = if started < 0 {
            started
        } else {
            git_fs_path_iconv(&mut iconv, &mut rewritten, &mut length)
        };
        let outcome = if converted < 0 {
            Err(Error::last_error(converted))
        } else if ptr::eq(rewritten, source) {
            Ok(None)
        } else {
            Ok(Some(std::slice::from_raw_parts(rewritten.cast::<u8>(), length).to_vec()))
        };
        git_fs_path_iconv_clear(&mut iconv);
        outcome
    }
}

/// Rewrites a decomposed UTF-8 file name to its precomposed form, as
/// `core.precomposeUnicode` asks for. `None` means the name stays as it is.
#[cfg(not(target_os = "macos"))]
pub fn precompose_unicode(_name: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    Ok(None)
}
