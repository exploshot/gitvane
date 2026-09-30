import { describe, expect, it } from 'vitest'
import { issueReferences, parseIssueReferences } from '@/composables/issueReferences'

describe('configured issue references', () => {
  const bindings = [{ connectionId: 'tracker', prefixes: ['NGG', 'MY_PROJECT'] }]
  it('keeps each occurrence and exact offsets without matching partial or unconfigured references', () => {
    const text = 'Fix NGG-21, MY_PROJECT-4 and NGG-21. XNGG-2 NGG-2suffix OTHER-1 ngg-1'
    const references = issueReferences(text, bindings)
    expect(references.map(reference => reference.issueId)).toEqual(['NGG-21', 'MY_PROJECT-4', 'NGG-21', 'NGG-1'])
    for (const reference of references) expect(text.slice(reference.start, reference.end).toUpperCase()).toBe(reference.issueId)
    expect(issueReferences('NGG-1', [])).toEqual([])
  })
  it('rejects regex syntax, ambiguous ownership and too many prefixes', () => {
    expect(() => issueReferences('NGG-1', [{ connectionId: 'a', prefixes: ['N.*'] }])).toThrow(RangeError)
    expect(issueReferences('NGG-1', [...bindings, { connectionId: 'other', prefixes: ['NGG'] }])).toEqual([])
    expect(() => issueReferences('', [{ connectionId: 'a', prefixes: Array.from({ length: 17 }, (_, i) => `P${i}`) }])).toThrow(RangeError)
  })
})

it('resolves numeric references only against the repository provider and recognizes merge requests separately', () => {
  const provider = { connectionId: 'github', fullPath: 'owner/repo' }
  expect(issueReferences('Fix #973 owner/repo#123 other/repo#7', [], provider).map(reference => reference.issueId)).toEqual(['#973', '#123'])
  expect(issueReferences('issue/973', [], provider).map(reference => reference.issueId)).toEqual(['#973'])
  expect(issueReferences('issue-973-fix', [], provider).map(reference => reference.issueId)).toEqual(['#973'])
  expect(parseIssueReferences('Fix !123').map(reference => reference.kind)).toEqual(['mergeRequest'])
  expect(issueReferences('Fix !123', [], provider)).toEqual([])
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
