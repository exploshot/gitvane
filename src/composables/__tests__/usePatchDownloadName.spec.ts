import { describe, expect, it } from 'vitest'

import { REVIEW_DIFF_FALLBACK_PATCH_NAME } from '@/constants/reviewDiff'
import { patchDownloadFileName } from '@/composables/usePatchDownloadName'

describe('patchDownloadFileName', () => {
  it('names the download after the file basename', () => {
    expect(patchDownloadFileName('src/components/GcButton.vue')).toBe('GcButton.vue.patch')
  })

  it('strips a windows-style path down to its basename', () => {
    expect(patchDownloadFileName('src\\components\\GcButton.vue')).toBe('GcButton.vue.patch')
  })

  it('discards a directory traversal prefix', () => {
    expect(patchDownloadFileName('../../etc/passwd')).toBe('passwd.patch')
  })

  it('strips control characters from the basename', () => {
    expect(patchDownloadFileName('report\n\t.txt')).toBe('report.txt.patch')
  })

  it('falls back to a constant name for an empty, dot or dot-dot basename', () => {
    expect(patchDownloadFileName('')).toBe(REVIEW_DIFF_FALLBACK_PATCH_NAME)
    expect(patchDownloadFileName('src/')).toBe(REVIEW_DIFF_FALLBACK_PATCH_NAME)
    expect(patchDownloadFileName('..')).toBe(REVIEW_DIFF_FALLBACK_PATCH_NAME)
  })
})
