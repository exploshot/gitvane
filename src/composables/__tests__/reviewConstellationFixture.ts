import type { ReviewConstellationProps } from '@/composables/reviewConstellationTypes'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'

export function constellationProps(): Required<ReviewConstellationProps> {
  return {
    analysis: null,
    manifest: null,
    pageErrors: {},
    pageWaiting: {},
    pageLoading: {},
    pageRecoveries: {},
    density: '10x',
    densityBusy: false,
    expandedNodeKeysByStackId: new Map(),
    selectedStackId: null,
    loading: false,
    analyzing: false,
    error: null,
    recovery: null,
    repositoryUnavailable: false,
    canRecover: false,
    recovering: false,
    fileDiffs: {},
    reviewTabId: null,
    baseOid: null,
    headOid: null,
    comments: [],
    prAuthor: '',
    localAnalysisMode: false,
  }
}

export function oneFileAnalysis() {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
      pullRequestId: 'pr', baseOid: '1'.repeat(40), headOid: '2'.repeat(40) },
    intent: 'Review file', summary: 'Inspect the file', confidence: null,
    stacks: [{ id: 'stack', title: 'Stack', explanation: 'Review', fileIds: ['file'] }],
    fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
    files: [{ id: 'file', path: 'src/file.ts', previousPath: null, reviewPriority: 'primary',
      changeKind: 'runtime', explanation: 'Review', lineCoverage: { kind: 'complete' }, sectionTree: null }],
  })
}
