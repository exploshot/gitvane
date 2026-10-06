import type { AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, DependencyComparison, DependencyInsight, DependencyAnalysisScope, ScheduledCorpusSnapshot } from '@/types/generated/bindings'
import type { DependencySelection } from '@/stores/dependencyInsights'

export const FIRST_SCHEDULER_GENERATION = 1
export const NEXT_SCHEDULER_GENERATION = 2
export const dependencyScope: DependencyAnalysisScope = { selectionId: 'test-selection', generation: 1, headRevision: 'head', baseRevision: 'base', ecosystems: ['npm'] }
export function dependencyInsight(name = 'example'): DependencyInsight {
  return {
    identity: { ecosystem: 'npm', name, aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' },
    declared: { raw: '^1.0.0', kind: 'caret', span: null },
    resolved: { version: '1.0.0', span: null, lockfilePath: 'pnpm-lock.yaml' },
    resolutionState: 'resolved', unsupportedReason: null, failureReason: null, findings: [],
    releases: { state: 'offline', latestWithinConstraint: null, latestStableOverall: null, majorUpgrade: false },
    provenance: { source: 'osvBulkExport', bundleRevisionSha256: 'a'.repeat(64), fetchedAtMillis: 1000, freshness: 'fresh' },
    status: 'clear',
  }
}
export function dependencySelection(name = 'example'): DependencySelection {
  return { version: '1.0.0', target: { repoPath: '/repo', review: null }, scope: dependencyScope, identity: dependencyInsight(name).identity }
}
export function dependencyComparison(): DependencyComparison {
  return { baseProvenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }],
    headProvenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], introduced: [{ primary: 'OSV-1', aliases: [] }], fixed: [], unchanged: [], added: [], removed: [], incomparable: [] }
}
export function advisoryCorpusStatus(recordCount = 1): AdvisoryCorpusStatus {
  return {
    provenance: dependencyInsight().provenance,
    recordCount,
    occupiedBytes: recordCount,
    budgetBytes: 1024,
    countsByEcosystem: [{ ecosystem: 'npm', count: recordCount }],
  }
}
export function corpusSyncOutcome(status: AdvisoryCorpusStatus): AdvisoryCorpusSyncOutcome {
  return {
    status,
    ecosystems: status.countsByEcosystem.map(row => ({ ecosystem: row.ecosystem,
      status: { ...status, recordCount: row.count, countsByEcosystem: [row] } })),
    imported: status.countsByEcosystem.map(row => row.ecosystem),
    failures: [],
  }
}
export function partialCorpusSyncOutcome(): AdvisoryCorpusSyncOutcome {
  const cargo = advisoryCorpusStatus(2)
  const absent: AdvisoryCorpusStatus = {
    ...cargo,
    provenance: { ...cargo.provenance, bundleRevisionSha256: null, fetchedAtMillis: null, freshness: 'absent' },
    recordCount: 0,
    occupiedBytes: 0,
    countsByEcosystem: [{ ecosystem: 'npm', count: 0 }],
  }
  const imported: AdvisoryCorpusStatus = { ...cargo, countsByEcosystem: [{ ecosystem: 'cratesIo', count: cargo.recordCount }] }
  return {
    status: { ...absent, recordCount: cargo.recordCount, occupiedBytes: cargo.occupiedBytes,
      countsByEcosystem: [...absent.countsByEcosystem, ...imported.countsByEcosystem] },
    ecosystems: [{ ecosystem: 'npm', status: absent }, { ecosystem: 'cratesIo', status: imported }],
    imported: ['cratesIo'],
    failures: [{ ecosystem: 'npm', reason: 'download', message: 'unexpected HTTP status' }],
  }
}
export function scheduledCorpusSnapshot(
  status: AdvisoryCorpusStatus | null = advisoryCorpusStatus(),
  generation = FIRST_SCHEDULER_GENERATION,
  message = 'scheduled sync failed',
): ScheduledCorpusSnapshot {
  return status === null
    ? { generation, outcome: null, error: { code: 'dependency_insights_rejected', message,
      refusal: { kind: 'dependencyInsights', reason: 'corpusSyncFailed' } } }
    : { generation, outcome: corpusSyncOutcome(status), error: null }
}
export function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void; reject: (reason: unknown) => void } {
  let resolve: (value: T) => void = () => { throw new Error('Deferred promise not initialized') }
  let reject: (reason: unknown) => void = () => { throw new Error('Deferred promise not initialized') }
  const promise = new Promise<T>((resolvePromise, rejectPromise) => { resolve = resolvePromise; reject = rejectPromise })
  return { promise, resolve, reject }
}
