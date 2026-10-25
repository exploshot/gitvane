import { describe, expect, it } from 'vitest'
import { branchIssueReferences, issueReferences, issueWorkBranchName, parseBranchIssueReferences, parseIssueReferences } from '@/composables/issueReferences'
import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { ISSUE_HOVER } from '@/constants/issueHover'

describe('configured issue references', () => {
  const bindings = [{ connectionId: 'tracker', prefixes: ['NGG', 'MY_PROJECT'] }]
  it('keeps each occurrence and exact offsets without matching partial or unconfigured references', () => {
    const text = 'Fix NGG-21, MY_PROJECT-4 and NGG-21. XNGG-2 NGG-2suffix OTHER-1 ngg-1'
    const references = issueReferences(text, bindings)
    expect(references.map(reference => reference.issueId)).toEqual(['NGG-21', 'MY_PROJECT-4', 'NGG-21', 'NGG-1'])
    for (const reference of references) expect(text.slice(reference.start, reference.end).toUpperCase()).toBe(reference.issueId)
    expect(issueReferences('NGG-1', [])).toEqual([])
  })
  it('rejects regex syntax and too many prefixes while retaining ambiguous owners', () => {
    expect(() => issueReferences('NGG-1', [{ connectionId: 'a', prefixes: ['N.*'] }])).toThrow(RangeError)
    expect(issueReferences('NGG-1', [...bindings, { connectionId: 'other', prefixes: ['NGG'] }])).toEqual([
      { kind: 'tracker', issueId: 'NGG-1', repository: null, start: 0, end: 5, connectionId: 'tracker', connectionIds: ['tracker', 'other'] },
    ])
    expect(() => issueReferences('', [{ connectionId: 'a', prefixes: Array.from({ length: 17 }, (_, i) => `P${i}`) }])).toThrow(RangeError)
  })
})

it('detects Jira project keys and derives a branch name', () => {
  const references = issueReferences('Complete PROJECT-123', [{ connectionId: 'jira-cloud', prefixes: ['PROJECT'] }])
  expect(references.map(reference => [reference.connectionId, reference.issueId])).toEqual([['jira-cloud', 'PROJECT-123']])
  expect(issueWorkBranchName('PROJECT-123', 'jira-cloud')).toBe('issue/PROJECT-123-jira-cloud')
})

it('resolves numeric references only against the repository provider and recognizes merge requests separately', () => {
  const provider = { connectionId: 'github', fullPath: 'owner/repo' }
  expect(issueReferences('Fix #973 owner/repo#123 other/repo#7', [], provider).map(reference => reference.issueId)).toEqual(['#973', '#123'])
  expect(issueReferences('issue/973-fix', [], provider).map(reference => reference.issueId)).toEqual(['#973'])
  expect(issueReferences('issue-973-fix', [], provider)).toEqual([])
  expect(parseIssueReferences('Fix !123').map(reference => reference.kind)).toEqual(['mergeRequest'])
  expect(issueReferences('Fix !123', [], provider)).toEqual([])
  const gitlab = { connectionId: 'gitlab', fullPath: 'owner/repo', kind: 'gitLab' as const }
  expect(issueReferences('Fix !123 and #124', [], gitlab).map(reference => [reference.kind, reference.issueId]))
    .toEqual([['mergeRequest', '!123'], ['provider', '#124']])
  expect(issueReferences('Fix !123', [], { ...gitlab, kind: 'gitHub' })).toEqual([])
})

it.each(['origin', 'team/fork'])('parses a Start work branch after the exact %s remote name', remoteName => {
  const name = `${remoteName}/issue/973-fix`
  const branch = { ...makeBranch(name, 'sha', 'remoteBranch'), remoteName }
  const references = parseBranchIssueReferences(branch)
  expect(references.map(reference => reference.issueId)).toEqual(['#973'])
  expect(name.slice(references[0]!.start, references[0]!.end)).toBe('973')
  expect(branchIssueReferences(branch, [], { connectionId: 'github', fullPath: 'owner/repo' }).map(reference => reference.issueId)).toEqual(['#973'])
})

it('does not guess a remote prefix when the typed remote name disagrees', () => {
  const branch = { ...makeBranch('origin/issue/973-fix', 'sha', 'remoteBranch'), remoteName: 'team/fork' }
  expect(parseBranchIssueReferences(branch)).toEqual([])
})

it('detects a tracker key in the short name of a remote Start work branch', () => {
  const branch = { ...makeBranch('team/fork/issue/NGG-978-fix', 'sha', 'remoteBranch'), remoteName: 'team/fork' }
  expect(branchIssueReferences(branch, [{ connectionId: 'tracker', prefixes: ['NGG'] }]).map(reference => reference.issueId)).toEqual(['NGG-978'])
})

it('matches qualified references against the complete repository path', () => {
  const provider = { connectionId: 'gitlab', fullPath: 'team/repo' }
  expect(issueReferences('other/team/repo#973 TEAM/REPO#974', [], provider).map(reference => reference.issueId)).toEqual(['#974'])
})

it('bounds parsing of repeated references without accepting a truncated number', () => {
  const occurrence = '#1 '
  const count = Math.floor(ISSUE_HOVER.maxScanLength / occurrence.length)
  const text = occurrence.repeat(count) + 'NGG-99'
  const references = parseIssueReferences(text)
  expect(references.length).toBeGreaterThan(1_000)
  expect(references).toHaveLength(count)
  expect(references[0]?.start).toBe(0)
  expect(references[count - 1]?.start).toBe((count - 1) * occurrence.length)
  const cutNumber = `${' '.repeat(ISSUE_HOVER.maxScanLength - 2)}#123`
  expect(parseIssueReferences(cutNumber)).toEqual([])
})

it('ignores numeric release segments and round-trips every generated issue branch shape', () => {
  expect(parseIssueReferences('release/2026/09')).toEqual([])
  expect(parseIssueReferences('fix/NGG-978/release/2026/09').map(reference => reference.issueId)).toEqual(['NGG-978'])
  for (const id of ['#973', 'NGG-978']) {
    const branch = issueWorkBranchName(id, 'multi-source-issues')
    expect(branch).not.toBeNull()
    expect(parseIssueReferences(branch!).map(reference => reference.issueId)).toEqual([id])
  }
  expect(issueWorkBranchName('#973', '../unsafe')).toBeNull()
})

it('enforces the shared prefix and issue-number bounds without partial issue matches', () => {
  const prefixes = Array.from({ length: 16 }, (_, index) => `P${index}`)
  const bindings = [{ connectionId: 'one', prefixes: prefixes.slice(0, 8) }, { connectionId: 'two', prefixes: prefixes.slice(8) }]
  expect(issueReferences('P0-1234567890 P15-1', bindings)).toHaveLength(2)
  expect(issueReferences('P0-12345678901 P0-12345678901suffix', bindings)).toEqual([])
  expect(issueReferences('A123456789012345-1', [{ connectionId: 'one', prefixes: ['A123456789012345'] }])).toHaveLength(1)
  expect(() => issueReferences('', [{ connectionId: 'one', prefixes: ['A1234567890123456'] }])).toThrow(RangeError)
  expect(() => issueReferences('', [{ connectionId: 'one', prefixes: Array.from({ length: 9 }, (_, index) => `A${index}`) }, { connectionId: 'two', prefixes: Array.from({ length: 9 }, (_, index) => `B${index}`) }])).toThrow(RangeError)
})
