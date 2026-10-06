import { describe, expect, it } from 'vitest'

import { pendingAgentSuggestionsForLine } from '@/constants/localAgentReview'
import type { LocalAgentReviewReport } from '@/api/localAgentReview'
import type { DiffFile, DiffLine } from '@/types/generated/bindings'

const REVISION = 'a'.repeat(40)
const OTHER_REVISION = 'b'.repeat(40)
const line: DiffLine = { origin: 'addition', oldLineno: null, newLineno: 7, content: 'new', rawContent: [] }
const file: DiffFile = {
  context: null, contextUnavailableReason: null, oldPath: 'src/old.ts', newPath: 'src/new.ts',
  status: 'renamed', binary: false, hunks: [],
}

function report(): LocalAgentReviewReport {
  return {
    runId: 'run-1', sourceRevisionOid: REVISION, dependencyAudit: 'Unknown', apiAudit: 'Review',
    suggestions: [
      { id: 'new', runId: 'run-1', sourceRevisionOid: REVISION, filePath: 'src/new.ts', side: 'new',
        line: 7, body: 'New side', replacement: null, state: 'pending' },
      { id: 'old', runId: 'run-1', sourceRevisionOid: REVISION, filePath: 'src/old.ts', side: 'old',
        line: 7, body: 'Old side', replacement: null, state: 'pending' },
      { id: 'rejected', runId: 'run-1', sourceRevisionOid: REVISION, filePath: 'src/new.ts', side: 'new',
        line: 7, body: 'Rejected', replacement: null, state: 'rejected' },
      { id: 'stale', runId: 'run-1', sourceRevisionOid: OTHER_REVISION, filePath: 'src/new.ts', side: 'new',
        line: 7, body: 'Stale', replacement: null, state: 'pending' },
    ],
  }
}

describe('pendingAgentSuggestionsForLine', () => {
  it('marks only pending suggestions on the pinned file side and line', () => {
    const reports = [report()]
    expect(reports[0]?.suggestions.length).toBeGreaterThanOrEqual(4)
    expect(pendingAgentSuggestionsForLine(reports, REVISION, file, line).map(item => item.id)).toEqual(['new'])
    expect(pendingAgentSuggestionsForLine(reports, REVISION, file, {
      ...line, origin: 'deletion', oldLineno: 7, newLineno: null,
    }).map(item => item.id)).toEqual(['old'])
    expect(pendingAgentSuggestionsForLine(reports, REVISION, file, { ...line, newLineno: 8 })).toEqual([])
    expect(pendingAgentSuggestionsForLine(reports, OTHER_REVISION, file, line)).toEqual([])
    expect(pendingAgentSuggestionsForLine(reports, REVISION, null, line)).toEqual([])
  })
})
