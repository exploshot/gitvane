import { describe, expect, it } from 'vitest'
import { REVIEW_FILE_PATH_TRUNCATE_LENGTH, reviewFilesCountLabel, truncateMiddlePath } from '@/constants/reviewDiff'

describe('reviewFilesCountLabel', () => {
  it('shows a bare loaded count once no more pages remain and metadata is absent', () => {
    expect(reviewFilesCountLabel(null, 625, false)).toBe('625')
  })
  it('shows a loaded-count-plus indicator while more pages remain and no total is known', () => {
    expect(reviewFilesCountLabel(null, 100, true)).toBe('100+')
  })

  it('uses provider metadata as the total while files are still streaming', () => {
    expect(reviewFilesCountLabel(3145, 500, true)).toBe('3145')
  })
})

describe('truncateMiddlePath', () => {
  it('returns short paths unchanged', () => {
    const path = 'src/a.ts'
    expect(truncateMiddlePath(path, REVIEW_FILE_PATH_TRUNCATE_LENGTH)).toBe(path)
  })
  it('middle-truncates a path longer than the configured length, preserving the extension', () => {
    const path = 'src/very/deeply/nested/package/module/tests/fixtures/test_guard_hooks.py'
    expect(path.length).toBeGreaterThan(REVIEW_FILE_PATH_TRUNCATE_LENGTH)
    const truncated = truncateMiddlePath(path, REVIEW_FILE_PATH_TRUNCATE_LENGTH)
    expect(truncated.length).toBeLessThan(path.length)
    expect(truncated).toContain('…')
    expect(truncated.endsWith('.py')).toBe(true)
    expect(path.startsWith(truncated.split('…')[0]!)).toBe(true)
  })
})
