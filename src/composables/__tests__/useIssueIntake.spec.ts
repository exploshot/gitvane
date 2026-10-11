import { describe, expect, it } from 'vitest'

import { issueIntakeEntryState } from '@/composables/useIssueIntake'
import { ISSUE_STATE_IDS } from '@/constants/repositoryIssues'

type Entry = Parameters<typeof issueIntakeEntryState>[0]

describe('useIssueIntake state presentation', () => {
  it('maps provider and tracker state to the shared filter ids', () => {
    const provider = { kind: 'provider', issue: { state: 'closed' } } as unknown as Entry
    const tracker = { kind: 'tracker', issue: { stateCategory: 'open' } } as unknown as Entry
    expect(issueIntakeEntryState(provider)).toBe(ISSUE_STATE_IDS.closed)
    expect(issueIntakeEntryState(tracker)).toBe(ISSUE_STATE_IDS.open)
  })
})
