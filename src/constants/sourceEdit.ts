import type { WorkingFileUnavailable } from '@/types/generated/bindings'

export const SOURCE_EDIT = {
  maximumBytes: 4 * 1024 * 1024,
  maximumDrafts: 20,
  editorRows: 18,
} as const

export const SOURCE_EDIT_COPY = {
  edit: 'Edit file',
  label: 'File contents',
  save: 'Save file',
  cancel: 'Cancel editing',
  loading: 'Opening file…',
  saving: 'Saving…',
  dirty: 'Unsaved changes',
  readOnly: 'Read-only',
  readOnlyReason: 'Only the working-tree comparison of the active checkout can be edited.',
  stale: 'The file changed on disk since it was opened. Your text is kept — save is refused until you reload.',
  published: 'Your text was written, but the file changed again immediately afterwards. Reload before editing further.',
  draftLimit: 'Too many files have unsaved edits. Save or cancel one before opening another.',
  reload: 'Discard my edits and reload',
  reloadReason: 'Replaces your unsaved text with the current file on disk.',
  failed: 'The file could not be saved. Your text is kept.',
  invalid: 'The file response did not match the expected shape.',
  tooLarge: 'The text exceeds the 4 MiB editing limit.',
} as const

export const SOURCE_UNAVAILABLE_COPY: Record<WorkingFileUnavailable, string> = {
  missing: 'This file is no longer present in the working tree.',
  notRegularFile: 'Only regular files without symlink ancestors can be edited.',
  binary: 'Binary files cannot be edited here.',
  notUtf8: 'Only valid UTF-8 text can be edited here.',
  tooLarge: 'Files larger than 4 MiB cannot be edited here.',
  unsupportedPlatform: 'File editing is unavailable on this platform.',
}
