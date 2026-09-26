use std::path::Path;
use std::ptr;

use crate::util::{Binding, IntoCString};
use crate::{raw, Blob, Buf, Error, Repository};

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
            try_call!(raw::git_filter_list_apply_to_buffer(
                output.raw(),
                filters.0,
                blob.content().as_ptr().cast(),
                blob.content().len()
            ));
        }
        Ok(output.to_vec())
    }

    #[doc = "Apply this repository's workdir-to-object filters to a buffer for a path."]
    pub fn filter_to_odb(&self, path: &Path, input: &[u8]) -> Result<Vec<u8>, Error> {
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
