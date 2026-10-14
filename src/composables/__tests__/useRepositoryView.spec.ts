import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { describe, expect, it } from 'vitest'

import { makeBranch, makeSignature } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { diffFilePath, diffStatBar, fileDiffStats, totalDiffStats } from '@/composables/useDiffStats'
import { refLabel, refTone, remoteNameOf } from '@/composables/useRefTone'
import { relativeLong, relativeShort } from '@/composables/useRelativeTime'
import { signatureInitials, signatureLabel } from '@/composables/useSignature'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { DIFF_STAT_BAR_SEGMENTS, RELATIVE_TIME_NOW_SECONDS } from '@/constants/repositoryView'
import type { RefTone } from '@/constants/repositoryView'
import type { DiffFile, DiffLineOrigin } from '@/types/generated/bindings'

const NOW_MS = 1_700_000_000_000
const NOW_SECONDS = Math.floor(NOW_MS / MILLISECONDS_PER_SECOND)
const MINUTE_SECONDS = 60
const HOUR_SECONDS = 3_600
const DAY_SECONDS = 86_400
const SHA = 'a'.repeat(40)
const REMOTE = 'origin'

function ago(seconds: number): number {
  return NOW_SECONDS - seconds
}

describe('useRelativeTime', () => {
  it('collapses anything younger than the now window', () => {
    expect(relativeShort(ago(RELATIVE_TIME_NOW_SECONDS - 1), NOW_MS)).toBe(REPOSITORY_COPY.now)
    expect(relativeLong(ago(RELATIVE_TIME_NOW_SECONDS - 1), NOW_MS)).toBe(REPOSITORY_COPY.now)
  })

  it('picks seconds, minutes, hours and days by elapsed size', () => {
    const cases: [number, number, string][] = [
      [RELATIVE_TIME_NOW_SECONDS, RELATIVE_TIME_NOW_SECONDS, 's'],
      [MINUTE_SECONDS * 5, 5, 'm'],
      [HOUR_SECONDS * 3, 3, 'h'],
      [DAY_SECONDS * 9, 9, 'd'],
    ]
    expect(cases.length).toBeGreaterThan(0)
    for (const [elapsed, amount, suffix] of cases) {
      expect(relativeShort(ago(elapsed), NOW_MS)).toBe(REPOSITORY_COPY.elapsed(amount, suffix))
    }
  })

  it('spells the unit out for the detail panel', () => {
    expect(relativeLong(ago(HOUR_SECONDS * 4), NOW_MS)).toContain('4')
    expect(relativeLong(ago(HOUR_SECONDS * 4), NOW_MS)).not.toBe(REPOSITORY_COPY.elapsed(4, 'h'))
  })

  it('never runs backwards for a commit stamped in the future', () => {
    expect(relativeShort(NOW_SECONDS + DAY_SECONDS, NOW_MS)).toBe(REPOSITORY_COPY.now)
  })
})

describe('useSignature', () => {
  it('derives initials from the first and last word and uppercases them', () => {
    expect(signatureInitials(makeSignature('ada lovelace', 0))).toBe('AL')
    expect(signatureInitials(makeSignature('Grace Brewster Hopper', 0))).toBe('GH')
    expect(signatureInitials(makeSignature('cargo', 0))).toBe('CA')
  })

  it('falls back to the anonymous mark and the email when there is no name', () => {
    const anonymous = makeSignature('   ', 0)
    expect(signatureInitials(anonymous)).toBe(SHELL_COPY.anonymousInitials)
    expect(signatureLabel(anonymous)).toBe(anonymous.email)
    expect(signatureLabel(makeSignature(' Ada ', 0))).toBe('Ada')
  })
})

describe('useRefTone', () => {
  it('tones every ref kind the sidebar and graph can show', () => {
    const head = { ...makeBranch('main', SHA), isHead: true }
    const tracked = { ...makeBranch('feature', SHA), upstream: `${REMOTE}/feature` }
    const cases: [RefTone, RefTone][] = [
      [refTone(head), 'head'],
      [refTone(tracked), 'tracked'],
      [refTone(makeBranch('draft', SHA)), 'untracked'],
      [refTone(makeBranch(`${REMOTE}/main`, SHA, 'remoteBranch')), 'remote'],
      [refTone(makeBranch('v1.0.0', SHA, 'tag')), 'tag'],
    ]
    expect(cases.length).toBeGreaterThan(0)
    for (const [actual, expected] of cases) expect(actual).toBe(expected)
    expect(refLabel(head)).toBe(REPOSITORY_COPY.headRef(head.name))
    expect(refLabel(tracked)).toBe(tracked.name)
  })

  it('reads the typed remote name including a slash', () => {
    expect(remoteNameOf(makeBranch(`${REMOTE}/main`, SHA, 'remoteBranch'))).toBe(REMOTE)
    expect(remoteNameOf(makeBranch('/main', SHA, 'remoteBranch'))).toBeNull()
    expect(remoteNameOf({ ...makeBranch('team/fork/main', SHA, 'remoteBranch'), remoteName: 'team/fork' })).toBe('team/fork')
  })
})

describe('useDiffStats', () => {
  it('counts additions and deletions per file and across the commit', () => {
    const stats = fileDiffStats(diffFile)
    const additions = mixedHunk.lines.filter((line) => line.origin === 'addition').length
    const deletions = mixedHunk.lines.filter((line) => line.origin === 'deletion').length
    expect(additions + deletions).toBeGreaterThan(0)
    expect(stats).toEqual({ additions, deletions })
    expect(totalDiffStats([diffFile, diffFile])).toEqual({
      additions: additions * 2, deletions: deletions * 2,
    })
    expect(totalDiffStats([])).toEqual({ additions: 0, deletions: 0 })
  })

  it('paints a fixed-width bar that keeps one segment for each side that changed', () => {
    const populated = diffStatBar({ additions: 1, deletions: 99 })
    expect(populated).toHaveLength(DIFF_STAT_BAR_SEGMENTS)
    expect(populated.filter((segment) => segment === 'addition')).toHaveLength(1)
    expect(diffStatBar({ additions: 99, deletions: 1 }).filter((segment) => segment === 'deletion'))
      .toHaveLength(1)
    expect(diffStatBar({ additions: 4, deletions: 0 }))
      .toEqual(Array.from({ length: DIFF_STAT_BAR_SEGMENTS }, (): DiffLineOrigin => 'addition'))
    expect(diffStatBar({ additions: 0, deletions: 0 })).toHaveLength(0)
  })

  it('prefers the new path and falls back to the old one, reporting neither as null', () => {
    expect(diffFilePath(diffFile)).toBe(diffFile.newPath)
    const deleted: DiffFile = { ...diffFile, newPath: null }
    expect(diffFilePath(deleted)).toBe(diffFile.oldPath)
    const pathless: DiffFile = { ...diffFile, newPath: null, oldPath: null }
    expect(diffFilePath(pathless)).toBeNull()
  })
})
