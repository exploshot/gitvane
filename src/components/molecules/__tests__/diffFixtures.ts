import type { DiffFile, DiffHunk } from '@/types/generated/bindings'

export const mixedHunk: DiffHunk = {
  selection: { id: 'opaque-selection', lines: { kind: 'wholeHunk' as const } },
  header: '@@ -8,3 +8,3 @@', oldStart: 8, oldLines: 3, newStart: 8, newLines: 3,
  lines: [
    { origin: 'context', oldLineno: 8, newLineno: 8, content: 'before\n', rawContent: [98] },
    { origin: 'deletion', oldLineno: 9, newLineno: null, content: 'removed\n', rawContent: [114] },
    { origin: 'addition', oldLineno: null, newLineno: 9, content: '<script>unsafe()</script>�\n', rawContent: [255] },
    { origin: 'context', oldLineno: 10, newLineno: 10, content: 'after\n', rawContent: [97] },
  ],
}

export const diffFile: DiffFile = {
  oldPath: 'before.ts', newPath: 'after.ts', status: 'renamed', binary: false, context: null, contextUnavailableReason: null, hunks: [mixedHunk],
}
