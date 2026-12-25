use std::cell::Cell;
use std::ffi::{CStr, CString};
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::OnceLock;
use std::{ptr, slice};

use libc::{c_char, c_int, c_void};

use crate::util::{bytes2path, Binding, IntoCString};
use crate::{panic, raw, Blob, Buf, Error, Repository};

/// The way content takes through an external filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterDirection {
    /// From the worktree into the object database.
    Clean,
    /// From the object database into the worktree.
    Smudge,
}

/// Filters the content of one path, given the values of its `filter` and
/// `working-tree-encoding` attributes. An encoding set without a
/// name reads `true` or `false`. `None` leaves the content unchanged.
pub type ExternalFilter<'a> = dyn FnMut(FilterDirection, Option<&str>, Option<&str>, &Path, &[u8]) -> Result<Option<Vec<u8>>, Error>
    + 'a;

struct Attributes {
    driver: Option<CString>,
    encoding: Option<CString>,
}

unsafe fn attribute_text(value: *const c_char) -> Option<CString> {
    (raw::git_attr_value(value) == raw::GIT_ATTR_VALUE_STRING)
        .then(|| CStr::from_ptr(value).to_owned())
}

unsafe fn encoding_label(value: *const c_char) -> Option<CString> {
    match raw::git_attr_value(value) {
        raw::GIT_ATTR_VALUE_TRUE => Some(c"true".to_owned()),
        raw::GIT_ATTR_VALUE_FALSE => Some(c"false".to_owned()),
        _ => attribute_text(value),
    }
}

fn utf8(value: &Option<CString>) -> Result<Option<&str>, Error> {
    value.as_deref().map(CStr::to_str).transpose().map_err(Error::from)
}

thread_local!(static EXTERNAL: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) });

struct RestoreExternal(*mut c_void);

impl Drop for RestoreExternal {
    fn drop(&mut self) {
        EXTERNAL.set(self.0);
    }
}

/// Runs `run` with `external` as the external filter of the current thread.
pub fn with_external_filter<T>(
    mut external: &mut ExternalFilter<'_>,
    run: impl FnOnce() -> T,
) -> Result<T, Error> {
    static REGISTERED: OnceLock<c_int> = OnceLock::new();
    let registered = *REGISTERED.get_or_init(|| {
        crate::init();
        let filter = Box::new(raw::git_filter {
            version: raw::GIT_FILTER_VERSION,
            attributes: c"filter working-tree-encoding".as_ptr(),
            initialize: None,
            shutdown: None,
            check: Some(check_external),
            apply: Some(apply_external),
            stream: None,
            cleanup: Some(free_attributes),
        });
        unsafe {
            raw::git_filter_register(
                c"external".as_ptr(),
                Box::into_raw(filter),
                raw::GIT_FILTER_DRIVER_PRIORITY,
            )
        }
    });
    if registered < 0 {
        return Err(Error::from_str("failed to register the external filter"));
    }
    let _restore = RestoreExternal(EXTERNAL.replace(ptr::from_mut(&mut external).cast()));
    Ok(run())
}

extern "C" fn check_external(
    _filter: *mut raw::git_filter,
    payload: *mut *mut c_void,
    _source: *const raw::git_filter_source,
    values: *mut *const c_char,
) -> c_int {
    unsafe {
        if EXTERNAL.get().is_null() || values.is_null() {
            return raw::GIT_PASSTHROUGH;
        }
        let driver = attribute_text(*values);
        let encoding = encoding_label(*values.add(1));
        if driver.is_none() && encoding.is_none() {
            return raw::GIT_PASSTHROUGH;
        }
        *payload = Box::into_raw(Box::new(Attributes { driver, encoding })).cast();
    }
    0
}

extern "C" fn apply_external(
    _filter: *mut raw::git_filter,
    payload: *mut *mut c_void,
    to: *mut raw::git_buf,
    from: *const raw::git_buf,
    source: *const raw::git_filter_source,
) -> c_int {
    let applied = panic::wrap(AssertUnwindSafe(|| unsafe {
        let external = EXTERNAL.get().cast::<&mut ExternalFilter<'_>>();
        if external.is_null() {
            return raw::GIT_PASSTHROUGH;
        }
        let input = match (*from).size {
            0 => &[][..],
            size => slice::from_raw_parts((*from).ptr.cast::<u8>(), size),
        };
        let path = bytes2path(CStr::from_ptr(raw::git_filter_source_path(source)).to_bytes());
        let attributes = &*(*payload).cast::<Attributes>();
        let direction = match raw::git_filter_source_mode(source) {
            raw::GIT_FILTER_TO_ODB => FilterDirection::Clean,
            _ => FilterDirection::Smudge,
        };
        let filtered = utf8(&attributes.driver).and_then(|driver| {
            (*external)(direction, driver, utf8(&attributes.encoding)?, path, input)
        });
        match filtered {
            Ok(None) => raw::GIT_PASSTHROUGH,
            Ok(Some(output)) => {
                #[expect(deprecated, reason = "remove if libgit2 drops it")]
                let stored = raw::git_buf_set(to, output.as_ptr().cast(), output.len());
                stored
            }
            Err(error) => error.raw_set_git_error(),
        }
    }));
    applied.unwrap_or(-1)
}

extern "C" fn free_attributes(_filter: *mut raw::git_filter, payload: *mut c_void) {
    if !payload.is_null() {
        drop(unsafe { Box::from_raw(payload.cast::<Attributes>()) });
    }
}

struct FilterList(*mut raw::git_filter_list);

impl Drop for FilterList {
    fn drop(&mut self) {
        unsafe { raw::git_filter_list_free(self.0) }
    }
}

impl Repository {
    /// Apply the worktree filters configured for `path` to `blob`.
    pub fn filter_to_worktree(&self, path: &Path, blob: &Blob<'_>) -> Result<Vec<u8>, Error> {
        let path = path.into_c_string()?;
        let mut filters = FilterList(ptr::null_mut());
        unsafe {
            try_call!(raw::git_filter_list_load(
                &mut filters.0,
                self.raw(),
                blob.raw(),
                path.as_ptr(),
                raw::GIT_FILTER_TO_WORKTREE,
                raw::GIT_FILTER_ALLOW_UNSAFE
            ));
        }
        if filters.0.is_null() {
            return Ok(blob.content().to_vec());
        }
        let output = Buf::new();
        unsafe {
            try_call!(raw::git_filter_list_apply_to_blob(output.raw(), filters.0, blob.raw()));
        }
        Ok(output.to_vec())
    }

    /// Whether a filter changes the content of `path` on its way from the
    /// worktree into the object database.
    pub fn has_filters_to_odb(&self, path: &Path) -> Result<bool, Error> {
        Ok(!self.filters_to_odb(path)?.0.is_null())
    }

    fn filters_to_odb(&self, path: &Path) -> Result<FilterList, Error> {
        let path = path.into_c_string()?;
        let mut filters = FilterList(ptr::null_mut());
        unsafe {
            try_call!(raw::git_filter_list_load(
                &mut filters.0,
                self.raw(),
                ptr::null_mut(),
                path.as_ptr(),
                raw::GIT_FILTER_TO_ODB,
                raw::GIT_FILTER_ALLOW_UNSAFE
            ));
        }
        Ok(filters)
    }

    #[doc = "Apply this repository's workdir-to-object filters to a buffer for a path."]
    pub fn filter_to_odb(&self, path: &Path, input: &[u8]) -> Result<Vec<u8>, Error> {
        let filters = self.filters_to_odb(path)?;
        if filters.0.is_null() {
            return Ok(input.to_vec());
        }
        let output = Buf::new();
        unsafe {
            try_call!(raw::git_filter_list_apply_to_buffer(
                output.raw(),
                filters.0,
                input.as_ptr().cast(),
                input.len()
            ));
        }
        Ok(output.to_vec())
    }
}
