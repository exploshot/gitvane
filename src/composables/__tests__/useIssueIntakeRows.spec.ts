import { describe, expect, it, vi } from 'vitest'
import { computed, ref } from 'vue'
import { useIssueIntakeRows } from '@/composables/useIssueIntakeRows'
import type { VisibleIssue } from '@/composables/useIssueIntake'

const entry = { kind: 'provider', key: 'github:1', issue: { number: 1, title: 'Issue', assignees: ['alice'] } } as unknown as VisibleIssue

describe('useIssueIntakeRows', () => {
  it('derives provider assignees and exact linked branches', () => {
    const rows = useIssueIntakeRows({ selectedKey: ref(null), menuKey: ref(null),
      listElement: ref(null), detailState: ref({ kind: 'idle' }), detailRequest: ref(0),
      branchLinks: ref(new Map([['#1', ['feature/one']]])), workspace: { tabs: [] }, now: ref(0),
      displayIssues: computed(() => [entry]), entryId: () => '#1', entryTitle: () => 'Issue',
      entryTime: () => null, open: vi.fn(), openTracker: vi.fn(), startWork: vi.fn(),
      getRepository: () => null, unavailableRepository: vi.fn(),
    } as unknown as Parameters<typeof useIssueIntakeRows>[0])
    expect(rows.entryAssignee(entry)).toBe('alice')
    expect(rows.linkedBranches(entry)).toEqual(['feature/one'])
  })
})
