import type { ProgrammeAnalysis, ProgrammePr, ProgrammeQuestion } from '@/types/generated/bindings'

export function programmePr(overrides: Partial<ProgrammePr> = {}): ProgrammePr {
  return {
    id: 'pr-1', programmeId: 'programme-1', key: 'CORE-1',
    source: { kind: 'local', branchRef: 'feature/core' },
    repositoryId: 'repo-1', repositoryState: { kind: 'available' },
    groupId: 'group-1', title: 'Core contract', stackId: null, stackPosition: null,
    status: 'waits-you', ci: 'green', contentHash: 'a'.repeat(64),
    steps: [{ id: 'step-1', label: 'Define contract', done: true, evidence: 'contract.rs:12' }],
    verifyChecks: [{ id: 'check-1', label: 'Contract regression', where: 'unit', outcome: 'passed', evidence: 'contract_roundtrip', observedAtMs: 1 }],
    size: 'S', estimatedMinutes: 15, updatedAtMs: 1,
    ...overrides,
  }
}

export function programmeQuestion(overrides: Partial<ProgrammeQuestion> = {}): ProgrammeQuestion {
  return {
    id: 'question-1', programmeId: 'programme-1', prId: 'pr-1', prompt: 'Choose scope',
    options: [{ id: 'option-1', label: 'Core only' }, { id: 'option-2', label: 'All repositories' }],
    recommendedOptionId: 'option-1', recommendationNote: 'This prose must remain hidden',
    required: true, contentHash: 'b'.repeat(64), source: 'rule', ruleId: 'scope', state: 'open',
    ...overrides,
  }
}

export function programmeAnalysis(): ProgrammeAnalysis {
  const pr = programmePr()
  const group = { id: 'group-1', programmeId: 'programme-1', label: 'Foundation', order: 0 }
  return {
    snapshot: {
      programme: {
        id: 'programme-1', title: 'Release programme', revision: 1, contentHash: 'c'.repeat(64),
        repositoryIds: ['repo-1'], agentQuestionsEnabled: false, createdAtMs: 1, updatedAtMs: 1,
      },
      groups: [group], prs: [pr], dependencies: [], questions: [programmeQuestion()], decisions: [], approvals: [], readMarks: [],
      buildWindow: { programmeId: 'programme-1', zone: 'Europe/Berlin', localStart: '23:00', localEnd: null, days: [0, 1, 2, 3, 4, 5, 6], enabled: true },
    },
    board: [{ bucket: 'needsAnswer', prIds: [pr.id] }],
    next: [{ prId: pr.id, key: pr.key, bucket: 'needsAnswer', reason: { unblockedKeys: [], unblockedCount: 0, eligibleDescendantCount: 0, size: pr.size, estimatedMinutes: pr.estimatedMinutes, contextSwitchCost: 0 } }],
    graph: { nodes: [pr], lanes: [group], blockingEdges: [], relatesEdges: [], criticalPath: null, blockingCycle: null },
    unavailableRepositories: [],
  }
}
