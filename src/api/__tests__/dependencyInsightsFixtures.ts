import type { DependencyComparison, DependencyInsight, DependencyAnalysisScope } from '@/types/generated/bindings'
import type { DependencySelection } from '@/stores/dependencyInsights'

export const dependencyScope: DependencyAnalysisScope = { selectionId: 'test-selection', generation: 1, headRevision: 'head', baseRevision: 'base', ecosystems: ['npm'] }
export function dependencyInsight(name = 'example'): DependencyInsight {
  return {
    identity: { ecosystem: 'npm', name, aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' },
    declared: { raw: '^1.0.0', kind: 'caret', span: null },
    resolved: { version: '1.0.0', span: null, lockfilePath: 'pnpm-lock.yaml' },
    resolutionState: 'resolved', unsupportedReason: null, findings: [],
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
export function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void; reject: (reason: unknown) => void } {
  let resolve: (value: T) => void = () => { throw new Error('Deferred promise not initialized') }
  let reject: (reason: unknown) => void = () => { throw new Error('Deferred promise not initialized') }
  const promise = new Promise<T>((resolvePromise, rejectPromise) => { resolve = resolvePromise; reject = rejectPromise })
  return { promise, resolve, reject }
}
