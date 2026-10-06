import { beforeEach, describe, expect, it, vi } from 'vitest'
import { dependencyInsightReport, fixtures } from '../../../qa/ipc-mock'
import * as api from '@/api/dependencyInsights'
import { corpusSyncOutcome, partialCorpusSyncOutcome, dependencyComparison, dependencyInsight, dependencyScope, deferred } from './dependencyInsightsFixtures'
import { DEPENDENCY_ONLINE_SCAN_ROW_LIMIT, DEPENDENCY_PAYLOAD_LIMITS } from '@/constants/dependencyInsights'
import type { AdvisoryCorpusStatus, AdvisoryFreshness, DependencyInsight, DependencyInsightReport, IpcError, SyncAdvisoryCorpusRequest } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({
  getDependencyInsight: vi.fn(), compareDependencies: vi.fn(), analyzeDependencies: vi.fn(),
  getAdvisoryCorpusStatus: vi.fn(), syncAdvisoryCorpus: vi.fn(), scanDependenciesOnline: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})
beforeEach(() => vi.resetAllMocks())
const load = () => api.getDependencyInsight('/repo', dependencyScope, { identity: dependencyInsight().identity, version: '1.0.0' })

describe('dependencyInsights API', () => {
  it('validates camelCase payloads and forwards the exact selection command arguments', async () => {
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: dependencyInsight() })
    await expect(load()).resolves.toEqual(dependencyInsight())
    expect(mocks.getDependencyInsight).toHaveBeenCalledWith({ repoPath: '/repo', review: null }, dependencyScope, { identity: dependencyInsight().identity, version: '1.0.0' })
  })
  it('preserves typed refusals without converting them to a successful payload', async () => {
    const error: IpcError = { code: 'dependency_insights_rejected', message: 'invalid corpus', refusal: { kind: 'dependencyInsights', reason: 'advisoryRecordInvalid' } }
    mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'error', error })
    await expect(api.getAdvisoryCorpusStatus()).rejects.toMatchObject({ ipcError: error })
  })
  it('rejects clear when provenance is stale, absent, or invalid', async () => {
    const fixture = dependencyInsight()
    const variants = { fresh: true, stale: false, absent: false, invalid: false } satisfies Record<AdvisoryFreshness, boolean>
    for (const [freshness, valid] of Object.entries(variants)) {
      mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...fixture, provenance: { ...fixture.provenance, freshness } } })
      if (valid) await expect(load()).resolves.toEqual(fixture)
      else await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
    }
    expect(mocks.getDependencyInsight.mock.calls.length).toBeGreaterThanOrEqual(4)
  })
  it('rejects malformed nested advisory fields and oversized collections', async () => {
    const fixture = dependencyInsight()
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...fixture, findings: [{ identifier: { primary: 'OSV-1', aliases: [] } }] } })
    await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...fixture, findings: Array.from({ length: DEPENDENCY_PAYLOAD_LIMITS.findings + 1 }, () => null) } })
    await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
  })
  it('rejects unresolved clear and missing fresh provenance fields', async () => {
    const fixture = dependencyInsight()
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...fixture, resolved: null } })
    await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...fixture, provenance: { ...fixture.provenance, bundleRevisionSha256: null } } })
    await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
  })
  it('validates reports, comparisons and corpus responses on every command', async () => {
    mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data: {} })
    mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data: {} })
    mocks.compareDependencies.mockResolvedValue({ status: 'ok', data: {} })
    mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: {} })
    mocks.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: {} })
    const requests = [api.analyzeDependencies('/repo', dependencyScope), api.scanDependenciesOnline('/repo', dependencyScope, []), api.compareDependencies('/repo', dependencyScope), api.getAdvisoryCorpusStatus(), api.syncAdvisoryCorpus({ ecosystems: ['npm'], budgetBytes: 1024, force: false })]
    await Promise.all(requests.map((request) => expect(request).rejects.toBeInstanceOf(api.DependencyInsightsApiError)))
    const observedCalls = Object.values(mocks).reduce((count, command) => count + command.mock.calls.length, 0)
    expect(observedCalls).toBeGreaterThanOrEqual(5)
  })
  it('preserves exact versions and rejects missing or contradictory range endpoints', async () => {
    const fixture = dependencyInsight()
    fixture.status = 'vulnerable'
    fixture.findings = [{ identifier: { primary: 'OSV-1', aliases: [] },
      affectedVersions: ['3.0.0'], affectedRanges: [{ kind: 'semver', introduced: '0', fixed: null, lastAffected: '2.0.0', limit: '2.1.0' }],
      fixedVersions: [], severity: { kind: 'unavailable' }, summary: '', links: [], sourceLicence: 'CC0-1.0', withdrawn: false }]
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: fixture })
    const result = await load()
    expect(result.findings.length).toBeGreaterThan(0)
    expect(result.findings[0]?.affectedVersions).toEqual(['3.0.0'])
    for (const range of [
      { kind: 'semver', introduced: '0', fixed: null },
      { kind: 'semver', introduced: '0', fixed: '2.1.0', lastAffected: '2.0.0', limit: null },
      { kind: 'unknown', introduced: '0', fixed: null, lastAffected: null, limit: null },
    ]) {
      mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...fixture, findings: [{ ...fixture.findings[0], affectedRanges: [range] }] } })
      await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
    }
    expect(mocks.getDependencyInsight.mock.calls.length).toBeGreaterThanOrEqual(4)
  })

})

it('accepts coherent corpus snapshots and rejects incomplete fresh coverage or contradictory counts', async () => {
  const data: AdvisoryCorpusStatus = { provenance: dependencyInsight().provenance, recordCount: 3, occupiedBytes: 4096, budgetBytes: 1048576,
    countsByEcosystem: [{ ecosystem: 'npm', count: 1 }, { ecosystem: 'cratesIo', count: 2 }] }
  mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data })
  await expect(api.getAdvisoryCorpusStatus()).resolves.toEqual(data)
  const request = { ecosystems: ['npm' as const, 'cratesIo' as const], budgetBytes: data.budgetBytes, force: false }
  mocks.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: corpusSyncOutcome(data) })
  await expect(api.syncAdvisoryCorpus(request)).resolves.toEqual(corpusSyncOutcome(data))
  expect(mocks.syncAdvisoryCorpus).toHaveBeenCalledWith(request)
  for (const countsByEcosystem of [[],
    [{ ecosystem: 'npm', count: 1 }, { ecosystem: 'npm', count: 2 }],
    [{ ecosystem: 'npm', count: 3 }, { ecosystem: 'cratesIo', count: 0 }],
    [{ ecosystem: 'npm', count: 1 }, { ecosystem: 'cratesIo', count: 1 }]]) {
    mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: { ...data, countsByEcosystem } })
    await expect(api.getAdvisoryCorpusStatus()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
  }
  expect(mocks.getAdvisoryCorpusStatus.mock.calls.length).toBeGreaterThanOrEqual(5)
  mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: { ...data, provenance: { ...data.provenance, freshness: 'absent' },
    countsByEcosystem: [{ ecosystem: 'npm', count: 3 }, { ecosystem: 'cratesIo', count: 0 }] } })
  await expect(api.getAdvisoryCorpusStatus()).resolves.toMatchObject({ provenance: { freshness: 'absent' } })
})

it('accepts a partial sync outcome and rejects missing ecosystem failure evidence', async () => {
  const outcome = partialCorpusSyncOutcome()
  const request = { ecosystems: ['npm' as const, 'cratesIo' as const], budgetBytes: outcome.status.budgetBytes, force: false }
  mocks.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: outcome })
  await expect(api.syncAdvisoryCorpus(request)).resolves.toEqual(outcome)
  mocks.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: { ...outcome, failures: [] } })
  await expect(api.syncAdvisoryCorpus(request)).rejects.toMatchObject({ ipcError: { code: 'validation' } })
})

it('Accepts exactly the reported enabled ecosystem subset and rejects unknown or duplicate ecosystems', async () => {
  const provenance = dependencyInsight().provenance
  const data = { provenance, recordCount: 3, occupiedBytes: 4096, budgetBytes: 1048576,
    countsByEcosystem: [{ ecosystem: 'npm' as const, count: 3 }] }
  mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data })
  mocks.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: corpusSyncOutcome(data) })
  await expect(api.getAdvisoryCorpusStatus()).resolves.toEqual(data)
  await expect(api.syncAdvisoryCorpus({ ecosystems: ['npm'], budgetBytes: data.budgetBytes, force: false })).resolves.toEqual(corpusSyncOutcome(data))
  mocks.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: { ...corpusSyncOutcome(data), status: { ...data,
    countsByEcosystem: [{ ecosystem: 'cratesIo', count: 3 }] } } })
  await expect(api.syncAdvisoryCorpus({ ecosystems: ['npm'], budgetBytes: data.budgetBytes, force: false }))
    .rejects.toMatchObject({ ipcError: { code: 'validation' } })
  const disabled = { ...data, recordCount: 0, countsByEcosystem: [],
    provenance: { ...provenance, freshness: 'absent' as const, bundleRevisionSha256: null, fetchedAtMillis: null } }
  mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: disabled })
  await expect(api.getAdvisoryCorpusStatus()).resolves.toEqual(disabled)
  for (const countsByEcosystem of [
    [{ ecosystem: 'npm', count: 1 }, { ecosystem: 'npm', count: 2 }],
    [{ ecosystem: 'npm', count: 3 }, { ecosystem: 'unknown', count: 0 }],
  ]) {
    mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: { ...data, countsByEcosystem } })
    await expect(api.getAdvisoryCorpusStatus()).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  }
  expect(mocks.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(4)
})

it('Snapshots the requested sync ecosystems before validating the response', async () => {
  const data = { provenance: dependencyInsight().provenance, recordCount: 1, occupiedBytes: 4096,
    budgetBytes: 1048576, countsByEcosystem: [{ ecosystem: 'npm' as const, count: 1 }] }
  const pending = deferred<{ status: 'ok'; data: ReturnType<typeof corpusSyncOutcome> }>()
  mocks.syncAdvisoryCorpus.mockReturnValue(pending.promise)
  const request: SyncAdvisoryCorpusRequest = { ecosystems: ['npm'], budgetBytes: data.budgetBytes, force: false }
  const syncing = api.syncAdvisoryCorpus(request)
  request.ecosystems.push('cratesIo')
  pending.resolve({ status: 'ok', data: corpusSyncOutcome(data) })
  await expect(syncing).resolves.toEqual(corpusSyncOutcome(data))
  expect(mocks.syncAdvisoryCorpus).toHaveBeenCalledWith({ ...request, ecosystems: ['npm'] })
})

it('Snapshots visible online selectors and rejects duplicate or oversized scans', async () => {
  const report = dependencyInsightReport()
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data: report })
  const selector = { identity: dependencyInsight().identity, version: '1.0.0' }
  const pending = api.scanDependenciesOnline('/repo', report.scope, [selector])
  selector.identity.name = 'changed-after-request'
  await expect(pending).resolves.toEqual(report)
  expect(mocks.scanDependenciesOnline).toHaveBeenCalledWith({ repoPath: '/repo', review: null }, report.scope,
    [{ identity: dependencyInsight().identity, version: '1.0.0' }])
  const repeated = { identity: dependencyInsight().identity, version: '1.0.0' }
  await expect(api.scanDependenciesOnline('/repo', report.scope, [repeated, repeated])).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  await expect(api.scanDependenciesOnline('/repo', report.scope,
    Array.from({ length: DEPENDENCY_ONLINE_SCAN_ROW_LIMIT + 1 }, () => repeated)))
    .rejects.toMatchObject({ ipcError: { code: 'validation' } })
  expect(mocks.scanDependenciesOnline).toHaveBeenCalledTimes(1)
})

it('rejects the wrong exact version and selection generation', async () => {
  const wrong = dependencyInsight()
  if (wrong.resolved === null) throw new Error('Resolved fixture required')
  wrong.resolved.version = '2.0.0'
  mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: wrong })
  await expect(load()).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data: {
    schemaVersion: 2, scope: { ...dependencyScope, generation: 0 }, insights: [dependencyInsight()],
    provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: false,
  } })
  await expect(api.analyzeDependencies('/repo', dependencyScope)).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  expect(mocks.getDependencyInsight).toHaveBeenCalledTimes(1)
  expect(mocks.analyzeDependencies).toHaveBeenCalledTimes(1)
})

it('refuses reports for another selection even when revisions match', async () => {
  const data = { schemaVersion: 2, scope: { ...dependencyScope, selectionId: 'other-view' },
    insights: [dependencyInsight()], provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: false }
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data })
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data })
  await expect(api.analyzeDependencies('/repo', dependencyScope)).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  await expect(api.scanDependenciesOnline('/repo', dependencyScope, [])).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  expect(mocks.analyzeDependencies).toHaveBeenCalledTimes(1)
  expect(mocks.scanDependenciesOnline).toHaveBeenCalledTimes(1)
})

it('preserves mixed report bundles and rejects missing duplicate contradictory or oversized evidence', async () => {
  const npm = dependencyInsight()
  const cargo = dependencyInsight('cargo-example')
  cargo.identity.ecosystem = 'cratesIo'
  cargo.identity.manifestPath = 'Cargo.toml'
  cargo.provenance.bundleRevisionSha256 = 'b'.repeat(DEPENDENCY_PAYLOAD_LIMITS.digest)
  cargo.provenance.freshness = 'stale'
  cargo.status = 'stale'
  const data: DependencyInsightReport = { schemaVersion: 2, scope: { ...dependencyScope, ecosystems: ['npm', 'cratesIo'] },
    insights: [npm, cargo], provenance: [npm, cargo].map(row => ({ ecosystem: row.identity.ecosystem, provenance: row.provenance })), truncated: false }
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data })
  const result = await api.analyzeDependencies('/repo', data.scope)
  expect(result.provenance.length).toBeGreaterThanOrEqual(2)
  expect(result).toEqual(data)
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data })
  await expect(api.scanDependenciesOnline('/repo', data.scope, [])).resolves.toEqual(data)
  for (const provenance of [undefined, npm.provenance, [], [data.provenance[0]],
    [...data.provenance, data.provenance[0]],
    data.provenance.map(bundle => ({ ...bundle, provenance: npm.provenance })),
    Array.from({ length: DEPENDENCY_PAYLOAD_LIMITS.insights + 1 }, () => data.provenance[0]),
  ]) {
    mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data: { ...data, provenance } })
    await expect(api.analyzeDependencies('/repo', data.scope)).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  }
  expect(mocks.analyzeDependencies.mock.calls.length).toBeGreaterThanOrEqual(8)
})

it('preserves different comparison sides and refuses missing or malformed side evidence', async () => {
  const data = dependencyComparison()
  for (const bundle of data.headProvenance) {
    bundle.provenance.bundleRevisionSha256 = 'b'.repeat(DEPENDENCY_PAYLOAD_LIMITS.digest)
    bundle.provenance.freshness = 'stale'
  }
  data.introduced = []
  data.incomparable = [dependencyInsight().identity]
  mocks.compareDependencies.mockResolvedValue({ status: 'ok', data })
  const result = await api.compareDependencies('/repo', dependencyScope)
  expect(result.baseProvenance.length + result.headProvenance.length).toBeGreaterThanOrEqual(2)
  expect(result).toEqual(data)
  for (const change of [{ baseProvenance: undefined }, { headProvenance: undefined },
    { headProvenance: [{ ecosystem: 'unrecognized', provenance: dependencyInsight().provenance }] },
    { baseProvenance: [...data.baseProvenance, ...data.baseProvenance] },
  ]) {
    mocks.compareDependencies.mockResolvedValue({ status: 'ok', data: { ...data, ...change } })
    await expect(api.compareDependencies('/repo', dependencyScope)).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  }
  expect(mocks.compareDependencies.mock.calls.length).toBeGreaterThanOrEqual(5)
})

it('accepts an empty report only with empty provenance', async () => {
  const data = { schemaVersion: 2, scope: dependencyScope, insights: [], provenance: [], truncated: false }
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data })
  await expect(api.analyzeDependencies('/repo', dependencyScope)).resolves.toEqual(data)
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data: { ...data,
    provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }] } })
  await expect(api.analyzeDependencies('/repo', dependencyScope)).rejects.toMatchObject({ ipcError: { code: 'validation' } })
  expect(mocks.analyzeDependencies).toHaveBeenCalledTimes(2)
})

it('preserves selective registry refusals and rejects a redirected row marked clear', async () => {
  const publicRow = dependencyInsight('public')
  const redirected = dependencyInsight('@company/private')
  redirected.identity.source = 'unsupported'
  redirected.resolutionState = 'unsupportedSource'
  redirected.resolved = null
  redirected.status = 'unsupported'
  redirected.releases.state = 'unsupported'
  const report: DependencyInsightReport = { schemaVersion: 2, scope: dependencyScope,
    insights: [publicRow, redirected], provenance: [{ ecosystem: 'npm', provenance: publicRow.provenance }], truncated: false }
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data: report })
  const received = await api.analyzeDependencies('/repo', dependencyScope)
  expect(received.insights.length).toBeGreaterThanOrEqual(2)
  expect(received.insights[0]).toEqual(publicRow)
  expect(received.insights[1]).toEqual(redirected)
  mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: redirected })
  await expect(api.getDependencyInsight('/repo', dependencyScope, { identity: redirected.identity, version: null })).resolves.toEqual(redirected)
  redirected.status = 'clear'
  await expect(api.analyzeDependencies('/repo', dependencyScope)).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
})

it('snapshots requested selectors and report scope before awaiting responses', async () => {
  const detail = deferred<{ status: 'ok'; data: DependencyInsight }>()
  mocks.getDependencyInsight.mockReturnValueOnce(detail.promise)
  const selector = { identity: dependencyInsight().identity, version: '1.0.0' }
  const selected = api.getDependencyInsight('/repo', dependencyScope, selector)
  selector.identity.manifestPath = 'other/package.json'
  selector.version = '2.0.0'
  detail.resolve({ status: 'ok', data: dependencyInsight() })
  await expect(selected).resolves.toEqual(dependencyInsight())
  const pending = deferred<{ status: 'ok'; data: DependencyInsightReport }>()
  mocks.analyzeDependencies.mockReturnValueOnce(pending.promise)
  const scope = { ...dependencyScope, ecosystems: [...dependencyScope.ecosystems] }
  const requested = { ...scope, ecosystems: [...scope.ecosystems] }
  const analyzing = api.analyzeDependencies('/repo', scope)
  scope.generation += 1
  scope.ecosystems.push('cratesIo')
  pending.resolve({ status: 'ok', data: { schemaVersion: 2, scope: requested,
    insights: [dependencyInsight()], provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: false } })
  await expect(analyzing).resolves.toMatchObject({ scope: requested })
  expect(mocks.analyzeDependencies).toHaveBeenCalledWith({ repoPath: '/repo', review: null }, requested)
})

it('refuses escaping selector paths before IPC and comparison evidence outside requested ecosystems', async () => {
  const selector = { identity: { ...dependencyInsight().identity, manifestPath: '../package.json' }, version: '1.0.0' }
  await expect(api.getDependencyInsight('/repo', dependencyScope, selector)).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
  expect(mocks.getDependencyInsight).not.toHaveBeenCalled()
  const data = dependencyComparison()
  expect(data.headProvenance.length).toBeGreaterThanOrEqual(1)
  for (const bundle of data.headProvenance) bundle.ecosystem = 'cratesIo'
  mocks.compareDependencies.mockResolvedValue({ status: 'ok', data })
  await expect(api.compareDependencies('/repo', dependencyScope)).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
})

it('preserves per-row release results for distinct constraints and installed versions', async () => {
  const first = dependencyInsight()
  first.releases = { state: 'known', latestWithinConstraint: '1.9.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  const second = dependencyInsight()
  second.declared.raw = '^2'
  second.resolved = { version: '2.0.0', span: null, lockfilePath: 'pnpm-lock.yaml' }
  second.releases = { state: 'known', latestWithinConstraint: '2.0.0', latestStableOverall: '2.0.0', majorUpgrade: false }
  const data = { schemaVersion: 2, scope: dependencyScope, insights: [first, second],
    provenance: [{ ecosystem: first.identity.ecosystem, provenance: first.provenance }], truncated: false }
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data })
  const result = await api.scanDependenciesOnline('/repo', dependencyScope, [])
  expect(result.insights.length).toBeGreaterThanOrEqual(2)
  expect(result.insights.map(row => row.releases)).toEqual([first.releases, second.releases])
})

it('rejects contradictory known and unknown release results', async () => {
  const row = dependencyInsight()
  const known = { state: 'known' as const, latestWithinConstraint: '1.9.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  for (const state of ['unknown', 'offline', 'unsupported'] as const) {
    mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...row, releases: { ...known, state } } })
    await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
  }
  mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: { ...row, releases: { ...known, latestStableOverall: null } } })
  await expect(load()).rejects.toBeInstanceOf(api.DependencyInsightsApiError)
  expect(mocks.getDependencyInsight.mock.calls.length).toBeGreaterThanOrEqual(4)
})

it('accepts QA dependency fixtures under the current scope and provenance contract', async () => {
  const report = dependencyInsightReport({ scope: dependencyScope })
  expect(report.insights.length).toBeGreaterThanOrEqual(1)
  expect(report.provenance.length).toBeGreaterThanOrEqual(1)
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data: fixtures.analyze_dependencies({ scope: dependencyScope }) })
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data: fixtures.scan_dependencies_online({ scope: dependencyScope }) })
  mocks.compareDependencies.mockResolvedValue({ status: 'ok', data: fixtures.compare_dependencies() })
  mocks.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: fixtures.get_advisory_corpus_status() })
  await expect(api.analyzeDependencies('/repo', report.scope)).resolves.toEqual(report)
  await expect(api.scanDependenciesOnline('/repo', report.scope, [])).resolves.toEqual(report)
  await expect(api.compareDependencies('/repo', report.scope)).resolves.toMatchObject({ baseProvenance: [], headProvenance: [] })
  const corpus = await api.getAdvisoryCorpusStatus()
  expect(corpus.countsByEcosystem.length).toBeGreaterThanOrEqual(2)
  expect(corpus.provenance.freshness).toBe('absent')
})

it('preserves unsupported empty constraints alongside normal release rows', async () => {
  const unsupported = dependencyInsight()
  unsupported.declared.raw = ''
  unsupported.releases = { state: 'unsupported', latestWithinConstraint: null, latestStableOverall: null, majorUpgrade: false }
  const normal = dependencyInsight('normal')
  normal.releases = { state: 'known', latestWithinConstraint: '1.9.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  const data: DependencyInsightReport = { schemaVersion: 2, scope: dependencyScope,
    insights: [unsupported, normal], provenance: [{ ecosystem: 'npm', provenance: normal.provenance }], truncated: false }
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data })
  const report = await api.scanDependenciesOnline('/repo', dependencyScope, [])
  expect(report.insights.length).toBeGreaterThanOrEqual(2)
  expect(report.insights.map(row => row.releases.state)).toEqual(['unsupported', 'known'])
})

it('forwards a null-path review target through all four dependency commands', async () => {
  const target: api.DependencyRepositoryTarget = { repoPath: null,
    review: { connectionId: 'account', remoteId: 'remote', fullPath: 'owner/repo', number: 2 } }
  const row = dependencyInsight()
  const selector = { identity: row.identity, version: row.resolved?.version ?? null }
  const data: DependencyInsightReport = { schemaVersion: 2, scope: dependencyScope, insights: [row],
    provenance: [{ ecosystem: row.identity.ecosystem, provenance: row.provenance }], truncated: false }
  mocks.getDependencyInsight.mockResolvedValue({ status: 'ok', data: row })
  mocks.analyzeDependencies.mockResolvedValue({ status: 'ok', data })
  mocks.scanDependenciesOnline.mockResolvedValue({ status: 'ok', data })
  mocks.compareDependencies.mockResolvedValue({ status: 'ok', data: dependencyComparison() })
  await api.getDependencyInsight(target, dependencyScope, selector)
  await api.analyzeDependencies(target, dependencyScope)
  await api.compareDependencies(target, dependencyScope)
  await api.scanDependenciesOnline(target, dependencyScope, [])
  expect(mocks.getDependencyInsight).toHaveBeenCalledWith(target, dependencyScope, selector)
  expect(mocks.analyzeDependencies).toHaveBeenCalledWith(target, dependencyScope)
  expect(mocks.compareDependencies).toHaveBeenCalledWith(target, dependencyScope)
  expect(mocks.scanDependenciesOnline).toHaveBeenCalledWith(target, dependencyScope, [])
})
