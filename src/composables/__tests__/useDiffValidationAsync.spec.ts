import { describe, expect, it } from 'vitest'

import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { isDiffFileArray, validateDiffFiles } from '@/composables/useDiffValidation'
import { DIFF_VALIDATION } from '@/constants/diffValidation'

function largeDiff() {
  const line = { ...mixedHunk.lines[0], rawContent: Array<number>(DIFF_VALIDATION.workPerYield * 2).fill(97) }
  return [{ ...diffFile, hunks: [{ ...mixedHunk, lines: [line] }] }]
}

describe('cooperative diff validation', () => {
  it('yields to navigation before a large payload finishes', async () => {
    const files = largeDiff()
    expect(files[0].hunks[0].lines[0].rawContent.length).toBeGreaterThan(DIFF_VALIDATION.workPerYield)
    let navigationRan = false
    const navigation = new Promise<void>(resolve => setTimeout(() => { navigationRan = true; resolve() }, 0))
    expect(await validateDiffFiles(files, () => true)).toBe(true)
    expect(navigationRan).toBe(true)
    await navigation
  })

  it('rejects an invalid byte after the first yielded chunk', async () => {
    const files = largeDiff()
    const bytes = files[0].hunks[0].lines[0].rawContent
    bytes[bytes.length - 1] = 256
    expect(isDiffFileArray(files)).toBe(false)
    expect(await validateDiffFiles(files, () => true)).toBe(false)
  })

  it('stops validating a stale request after yielding', async () => {
    let current = true
    const cancellation = new Promise<void>(resolve => setTimeout(() => { current = false; resolve() }, 0))
    expect(await validateDiffFiles(largeDiff(), () => current)).toBe(false)
    await cancellation
  })

  it.each([
    null,
    [{ ...diffFile, hunks: null }],
    [{ ...diffFile, oldPath: null, newPath: null }],
    [{ ...diffFile, hunks: [{ ...mixedHunk, selection: {} }] }],
    [{ ...diffFile, hunks: [{ ...mixedHunk, lines: [{ ...mixedHunk.lines[0], oldLineno: null }] }] }],
  ])('preserves malformed DTO rejection for %j', async value => {
    expect(isDiffFileArray(value)).toBe(false)
    expect(await validateDiffFiles(value, () => true)).toBe(false)
  })
})
