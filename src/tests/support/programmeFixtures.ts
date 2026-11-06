import type {
  FlowExecution, ProgrammeAnalysis, ProgrammePr, ProgrammeQuestion, ProgrammeSnapshot,
} from '@/types/generated/bindings'

export function programmeSnapshot(): ProgrammeSnapshot {
  return {
    programme: { id: 'programme-1', title: 'Programme one', revision: 1, contentHash: 'a'.repeat(64),
      repositoryIds: ['repo-1'], agentQuestionsEnabled: false, createdAtMs: 1, updatedAtMs: 1 },
    groups: [{ id: 'group-1', programmeId: 'programme-1', label: 'Changes', order: 0 }],
    prs: [{ id: 'pr-2', programmeId: 'programme-1', key: 'GV-2', source: { kind: 'local', branchRef: 'refs/heads/GV-2' },
      repositoryId: 'repo-1', repository: { owner: 'acme', name: 'core', localPath: '/work/core' },
      repositoryState: { kind: 'available' }, groupId: 'group-1', title: 'Implement approved plan',
      stackId: null, stackPosition: null, status: 'not-started', ci: 'green', contentHash: 'b'.repeat(64),
      steps: [{ id: 'step-1', label: 'Preserve existing settings', done: false, evidence: null }],
      verifyChecks: [{ id: 'check-1', label: 'Settings migration passes', where: 'unit', outcome: 'planned',
        evidence: null, observedAtMs: null }], size: 'S', estimatedMinutes: 10, updatedAtMs: 1 }],
    dependencies: [],
    questions: [{ id: 'question-1', programmeId: 'programme-1', prId: 'pr-2', prompt: 'Which migration?',
      options: [{ id: 'option-1', label: 'Preserve settings' }], recommendedOptionId: 'option-1',
      recommendationNote: null, required: true, contentHash: 'c'.repeat(64), source: 'manual',
      ruleId: null, state: 'answered' }],
    decisions: [{ questionId: 'question-1', optionId: 'option-1', note: 'Keep older projects working',
      answeredBy: 'reviewer', answeredAtMs: 1, questionContentHash: 'c'.repeat(64) }],
    approvals: [], readMarks: [], buildWindow: null,
  }
}

export function programmeExecution(state: FlowExecution['state'] = 'completed'): FlowExecution {
  return {
    id: 'execution-1', flowId: 'flow-1', version: 1,
    definition: { version: 1, id: 'flow-1', name: 'Build PR', limits: { max_parallel_agents: 1, max_steps: 4 },
      nodes: [], edges: [] },
    package: { repositoryPath: '/repo', title: 'Build GV-2', brief: 'Implement the plan',
      targetBranch: 'refs/heads/GV-2', plan: null },
    plan: [], state, currentNodeId: 'worker', revision: 1, nodes: [], events: [], createdAtMs: 1, updatedAtMs: 1,
  }
}

export function programmePr(overrides: Partial<ProgrammePr> = {}): ProgrammePr {
  return {
    id: 'pr-1', programmeId: 'programme-1', key: 'CORE-1',
    source: { kind: 'local', branchRef: 'feature/core' },
    repositoryId: 'repo-1', repository: { owner: 'acme', name: 'core', localPath: '/work/core' },
    repositoryState: { kind: 'available' },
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
