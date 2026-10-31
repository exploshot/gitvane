import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { ForeignStackDetection, ForeignStackProbeResult, StackForeignStackSource } from '@/composables/useStackPlan'
import { stackUpstreamMergeProbes } from '@/composables/useStackPlan'
import { STACK_COPY, STACK_NODE_VERDICT_LABELS, STACK_REFUSAL_COPY, STACK_UPSTREAM_MERGE_SCAN_LIMIT } from '@/constants/stacks'
import { STACK_VIEW_COPY } from '@/constants/stackView'
import { isStaleCheckoutRefusal, stackRefusalMessage, upstreamMergeReparentOffered, useStacksStore } from '@/stores/stacks'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'
import {
  branchTipsFixture,
  diamondPreviewAllVerdicts,
  diamondStackFixture,
  graphiteImportPreviewFixture,
  graphiteSnapshotFixture,
  GRAPHITE_TOOL,
  linearStackFixture,
  mergedDetectionFixture,
  NODE_A_SHA,
  partiallyMergedDetectionFixture,
  pausedStackOperationFixture,
  providerBinding,
  stackEdge,
  stackNode,
  stackBackupRestoreFixture,
  stackCheckoutRefreshFixture,
  stackImportOutcomeFixture,
  stackOperationFixture,
  stackPause,
  TRUNK_SHA,
} from '@/tests/support/stackFixtures'
import { camelCasedRustEnumVariants } from '@/tests/support/rustSource'
import type {
  ForeignStackTool,
  IpcError,
  IpcStackRefusal,
  Stack,
  StackImportPreview,
  StackNodePreviewVerdict,
  StackPreview,
  StackRestorePoint,
  StackSubmissionPreview,
  StackSubmissionReceipt,
} from '@/types/generated/bindings'

function chainStackFixture(id: string, seed: number): Stack {
  const parentOid = seed.toString(16).padStart(40, '0')
  const childOid = (seed + 1).toString(16).padStart(40, '0')
  return diamondStackFixture({
    id,
    nodes: [stackNode(`gen/${id}/a`, parentOid), stackNode(`gen/${id}/b`, childOid)],
    edges: [stackEdge(`gen/${id}/a`, 'main', TRUNK_SHA), stackEdge(`gen/${id}/b`, `gen/${id}/a`, parentOid)],
  })
}

function submissionPreviewFixture(stack: Stack): StackSubmissionPreview {
  const stackId = stack.id
  const binding = providerBinding(17, 'main')
  const layer = { branchName: 'feature/a', tipOid: 'a'.repeat(40), providerBinding: binding }
  return {
    repositoryIdentity: 'repo', stackId, stackSchemaVersion: 1, trunkBranch: 'main', remoteName: 'origin',
    rootBranch: null,
    layersBottomToTop: [layer],
    observedRemoteTips: stack.nodes.map((node) => ({
      branchName: node.branchName,
      tip: { kind: 'atOid', oid: node.branchName === layer.branchName ? 'b'.repeat(40) : node.tipOid },
    })),
    providerSyncSteps: [],
    plannedActions: [
      { kind: 'leasePush', layer, leaseFence: { kind: 'atOid', oid: 'b'.repeat(40) } },
      { kind: 'retargetBase', branchName: layer.branchName, binding, projectedBase: { branchName: layer.branchName, targetBranch: 'main' } },
    ],
    providerProjection: { stackId, nativeChains: [], nativeChildByBranch: {}, baseChains: [], changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [] },
  }
}

function submissionReceiptFixture(): StackSubmissionReceipt {
  return { operationId: 'submission-1', outcome: { kind: 'completed' } }
}

function rejectedSubmissionReceiptFixture(): StackSubmissionReceipt {
  const binding = providerBinding(17, 'main')
  const layer = { branchName: 'feature/a', tipOid: 'a'.repeat(40), providerBinding: binding }
  const action = { kind: 'retargetBase' as const, branchName: layer.branchName, binding, projectedBase: { branchName: layer.branchName, targetBranch: 'main' } }
  return {
    operationId: 'submission-1',
    outcome: { kind: 'rejected', firstRejection: { kind: 'provider', action }, inconsistentProviderBindings: [binding], unattemptedActions: [action] },
  }
}

const mockCommands = vi.hoisted(() => ({
  listStacksForRepository: vi.fn(),
  stackRevision: vi.fn(),
  adoptStackCandidate: vi.fn(),
  getWorktreeOverlaps: vi.fn(),
  getStackProviderProjection: vi.fn(),
  readStackBranchSummaries: vi.fn(),
  createStack: vi.fn(),
  updateStack: vi.fn(),
  previewStackRestack: vi.fn(),
  applyStackRestack: vi.fn(),
  continueStackRestack: vi.fn(),
  skipStackRestackNode: vi.fn(),
  abortStackRestack: vi.fn(),
  restoreStackBackup: vi.fn(),
  refreshStackRestoreCheckouts: vi.fn(),
  listIncompleteStackOperations: vi.fn(),
  listRecoverableStackOperations: vi.fn(),
  listStackRestorePoints: vi.fn(),
  previewStackImport: vi.fn(),
  confirmStackImport: vi.fn(),
  detectStackMerge: vi.fn(),
  reparentStackOntoMergedUpstream: vi.fn(),
  resetBranch: vi.fn(),
  pushBranch: vi.fn(),
  previewStackSubmission: vi.fn(),
  confirmStackSubmission: vi.fn(),
}))

const tauri = vi.hoisted(() => ({ isTauri: vi.fn(), listen: vi.fn() }))
vi.mock('@tauri-apps/api/core', async importOriginal => ({ ...await importOriginal<typeof import('@tauri-apps/api/core')>(), isTauri: tauri.isTauri }))
vi.mock('@tauri-apps/api/event', async importOriginal => ({ ...await importOriginal<typeof import('@tauri-apps/api/event')>(), listen: tauri.listen }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const listing = (stacks: unknown[]) => ok({ stacks, candidates: [], rejected: [], discoveryState: 'available' })
const err = (message: string) => ({ status: 'error' as const, error: { code: 'ipc' as const, message } })
const refused = (
  reason:
    | 'restackPreviewStale'
    | 'stackAlreadyExists'
    | 'restackRestorePointMissing'
    | 'checkedOutBranchStale'
    | 'stackCheckoutRefreshNothingStale'
    | 'foreignMembershipChoiceUnoffered',
) => ({
  status: 'error' as const,
  error: { code: 'stack' as const, message: reason, refusal: { kind: 'stack' as const, reason } } as IpcError,
})

const repoPath = '/qa/gitvane'
const FOREIGN_OPERATION_ID = '00000000-0000-4000-8000-0000000000ff'
const RESTORED_BRANCHES = ['feature/b', 'feature/c']
const STALE_CHECKOUT_BRANCHES = ['feature/c']
const EXPECTED_STALE_CHECKOUT_COUNT = 1

function liveTips(stacks: readonly Stack[], overrides: Readonly<Record<string, string>> = {}): ReadonlyMap<string, string> {
  const recorded = Object.fromEntries(stacks.flatMap((stack) => stack.nodes.map((node) => [node.branchName, node.tipOid])))
  return branchTipsFixture({ ...recorded, ...overrides })
}

const DELETED_PARENT_BRANCH = 'feature/a'

function deletedParentTips(stack: Stack): ReadonlyMap<string, string> {
  return new Map([...liveTips([stack])].filter(([branchName]) => branchName !== DELETED_PARENT_BRANCH))
}

function reparentRefused(reason: 'reparentParentBranchGoneUnmerged') {
  return {
    status: 'error' as const,
    error: { code: 'stack' as const, message: reason, refusal: { kind: 'stack' as const, reason } } as IpcError,
  }
}

const MUTATING_COMMANDS = [
  mockCommands.applyStackRestack,
  mockCommands.continueStackRestack,
  mockCommands.skipStackRestackNode,
  mockCommands.abortStackRestack,
  mockCommands.restoreStackBackup,
  mockCommands.refreshStackRestoreCheckouts,
  mockCommands.confirmStackImport,
  mockCommands.reparentStackOntoMergedUpstream,
  mockCommands.resetBranch,
  mockCommands.pushBranch,
]

function mutatingCalls(): number {
  return MUTATING_COMMANDS.reduce((total, command) => total + command.mock.calls.length, 0)
}

beforeEach(() => {
  setActivePinia(createPinia())
  tauri.isTauri.mockReset()
  tauri.isTauri.mockReturnValue(false)
  tauri.listen.mockReset()
  Object.values(mockCommands).forEach((command) => { command.mockReset() })
  mockCommands.getWorktreeOverlaps.mockResolvedValue(ok({
    generation: 'overlap-generation', overlaps: [], unavailable: [], truncated: [],
  }))
  mockCommands.previewStackImport.mockResolvedValue(ok(null))
  mockCommands.listIncompleteStackOperations.mockResolvedValue(ok([]))
  mockCommands.listRecoverableStackOperations.mockResolvedValue(ok([]))
  mockCommands.listStackRestorePoints.mockResolvedValue(ok([]))
  mockCommands.updateStack.mockImplementation(async (_repoPath: string, stack: Stack) => ok(stack))
})

describe('useStacksStore', () => {
  it('omits a transient background stack projection failure from Messages', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const stack = diamondStackFixture()
      mockCommands.getStackProviderProjection.mockResolvedValueOnce({ status: 'error', error: {
        code: 'repository_metadata_changed',
        message: 'validation rejected input: repository metadata changed: RegisteredWorktreeCommonIdentity',
      } }).mockResolvedValue(ok({ stackId: stack.id, nativeChildByBranch: {}, nativeChains: [], baseChains: [],
        changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [] }))
      const store = useStacksStore()
      const projection = store.getStackProviderProjection(repoPath, stack, () => true)
      await vi.advanceTimersByTimeAsync(0)
      expect(mockCommands.getStackProviderProjection).toHaveBeenCalledOnce()
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(await projection).toMatchObject({ stackId: stack.id })
      expect(mockCommands.getStackProviderProjection).toHaveBeenCalledTimes(2)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('omits a transient stack creation refusal from Messages', async () => {
    const store = useStacksStore()
    store.repoState(repoPath).loadState = 'ready'
    useRepositoryStore().$patch({ repoPath, loadState: 'ready' })
    mockCommands.createStack.mockResolvedValue({ status: 'error', error: {
      code: 'repository_metadata_changed', message: 'RegisteredWorktreeCommonIdentity',
    } })

    expect(await store.createStack(repoPath, 'Delivery', 'main', 'feature/a')).toBe(false)
    expect(mockCommands.createStack).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('attributes an invalid stack rename to its repository', async () => {
    const stack = linearStackFixture()
    const store = useStacksStore()
    store.repoState(repoPath).loadState = 'ready'
    store.repoState(repoPath).stacks = [stack]

    expect(await store.renameStack(repoPath, stack, ' ')).toBe(false)
    expect(mockCommands.updateStack).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toMatchObject([{
      source: STACK_VIEW_COPY.renameStack, text: STACK_VIEW_COPY.nameRequired,
      failure: { kind: 'stack-rename', repository: repoPath },
    }])
  })

  it('omits a transient stack rename refusal from Messages', async () => {
    const stack = linearStackFixture()
    const store = useStacksStore()
    store.repoState(repoPath).loadState = 'ready'
    store.repoState(repoPath).stacks = [stack]
    mockCommands.updateStack.mockResolvedValue({ status: 'error', error: {
      code: 'repository_metadata_changed', message: 'RegisteredWorktreeCommonIdentity',
    } })

    expect(await store.renameStack(repoPath, stack, 'Renamed')).toBe(false)
    expect(mockCommands.updateStack).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('drops three consecutive superseded overlap requests before Messages', async () => {
    const store = useStacksStore()
    store.repoState(repoPath).discoveryState = 'available'
    mockCommands.getWorktreeOverlaps.mockResolvedValue({ status: 'error', error: {
      code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'superseded by a newer overlap request',
    } })
    for (let request = 0; request < 3; request += 1) await store.refreshOverlaps(repoPath)
    expect(mockCommands.getWorktreeOverlaps).toHaveBeenCalledTimes(3)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reports a user-requested overlap cancellation once', async () => {
    const store = useStacksStore()
    store.repoState(repoPath).discoveryState = 'available'
    mockCommands.getWorktreeOverlaps.mockResolvedValue({ status: 'error', error: {
      code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'requested by user',
    } })
    await store.refreshOverlaps(repoPath)
    expect(mockCommands.getWorktreeOverlaps).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reports a stack-load cancellation once', async () => {
    const store = useStacksStore()
    mockCommands.listStacksForRepository.mockResolvedValue({ status: 'error', error: {
      code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'scheduler shutdown',
    } })
    await store.load(repoPath)
    expect(mockCommands.listStacksForRepository).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['result', 'rejection'] as const)('waits for a %s stack metadata race within the same load', async failure => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const changed = { code: 'repository_metadata_changed' as const, message: 'Repository changed.' }
      if (failure === 'result') mockCommands.listStacksForRepository.mockResolvedValueOnce({ status: 'error', error: changed })
      else mockCommands.listStacksForRepository.mockRejectedValueOnce(changed)
      mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
      const store = useStacksStore()
      const load = store.load(repoPath)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.repoState(repoPath).loadState).toBe('loading')
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      await load
      expect(mockCommands.listStacksForRepository).toHaveBeenCalledTimes(2)
      expect(store.repoState(repoPath).loadState).toBe('ready')
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('waits for a stack revision metadata race during reload', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
      mockCommands.stackRevision.mockResolvedValueOnce({ status: 'error', error: {
        code: 'repository_metadata_changed', message: 'Repository changed.',
      } }).mockResolvedValue({ status: 'ok', data: 1 })
      const store = useStacksStore()
      const reload = store.reload(repoPath)
      await vi.advanceTimersByTimeAsync(0)
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      await reload
      expect(mockCommands.stackRevision).toHaveBeenCalledTimes(2)
      expect(store.repoState(repoPath).loadState).toBe('ready')
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('reports one genuine overlap failure', async () => {
    const store = useStacksStore()
    store.repoState(repoPath).discoveryState = 'available'
    mockCommands.getWorktreeOverlaps.mockResolvedValue({ status: 'error', error: {
      code: 'git', message: 'repository read failed',
    } })
    await store.refreshOverlaps(repoPath)
    expect(mockCommands.getWorktreeOverlaps).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe('git')
  })

  it('unlistens on disposal and registers one callback after re-init', async () => {
    tauri.isTauri.mockReturnValue(true)
    const handlers: Array<{ callback: (event: { payload: unknown }) => void; active: boolean }> = []
    tauri.listen.mockImplementation((_name: string, callback: (event: { payload: unknown }) => void) => {
      const handler = { callback, active: true }
      handlers.push(handler)
      return Promise.resolve(() => { handler.active = false })
    })
    const first = useStacksStore()
    first.repoState(repoPath)
    first.ensureOverlapListener()
    first.ensureOverlapListener()
    await Promise.resolve()
    expect(tauri.listen).toHaveBeenCalledTimes(1)
    first.$dispose()
    expect(handlers[0]?.active).toBe(false)
    const next = useStacksStore()
    next.repoState(repoPath)
    next.ensureOverlapListener()
    next.ensureOverlapListener()
    await Promise.resolve()
    expect(tauri.listen).toHaveBeenCalledTimes(2)
    for (const handler of handlers) if (handler.active) handler.callback({ payload: { repoPath, generation: 'updated' } })
    await Promise.resolve()
    expect(mockCommands.getWorktreeOverlaps).toHaveBeenCalledTimes(1)
    next.$dispose()
    expect(handlers.every(handler => !handler.active)).toBe(true)
  })
  it('rejects malformed branch summary OIDs before offering a tip mutation', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA, baseOid: TRUNK_SHA,
      tipOid: 'not-an-oid', ahead: 1, behind: 0, filesChanged: 1,
      additions: 1, deletions: 0, commits: [], commitsTruncated: false,
      checkedOut: false, canAdoptTip: true, pullRequest: null, unavailable: null,
    }]))
    const store = useStacksStore()
    await store.load(repoPath)
    await store.readBranchSummaries(repoPath, stack)
    expect(store.stateFor(repoPath).branchSummaryState).toBe('error')
    expect(store.stateFor(repoPath).branchSummaries).toHaveLength(0)
    expect(await store.adoptBranchTip(repoPath, stack, 'feature/a')).toBe(false)
    expect(mockCommands.updateStack).not.toHaveBeenCalled()
  })
  it('rejects unknown branch unavailable reasons from IPC', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA, baseOid: TRUNK_SHA,
      tipOid: NODE_A_SHA, ahead: 1, behind: 0, filesChanged: 1,
      additions: 1, deletions: 0, commits: [], commitsTruncated: false,
      checkedOut: false, canAdoptTip: false, pullRequest: null, unavailable: 'untrustedReason',
    }]))
    const store = useStacksStore()
    await store.load(repoPath)
    await store.readBranchSummaries(repoPath, stack)
    expect(store.stateFor(repoPath).branchSummaryState).toBe('error')
    expect(store.stateFor(repoPath).branchSummaries).toHaveLength(0)
  })
  it('NGG-927 orders restore points newest first with unknown dates last and stable ties', async () => {
    const operation = stackOperationFixture()
    const point = {
      operationId: operation.id, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_A_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs,
      status: { kind: 'restorable' as const },
    }
    const points = [
      { ...point, operationId: 'a-old', writtenAtUnixMs: 100 },
      { ...point, operationId: 'c-unknown', writtenAtUnixMs: null },
      { ...point, operationId: 'z-new', writtenAtUnixMs: 300 },
      { ...point, operationId: 'b-middle', writtenAtUnixMs: 200 },
      { ...point, operationId: 'y-new', writtenAtUnixMs: 300 },
    ]
    mockCommands.listStackRestorePoints.mockResolvedValue(ok(points))
    const store = useStacksStore()
    await store.loadRestorePoints(repoPath)
    const loaded = store.stateFor(repoPath).restorePoints
    expect(loaded).toHaveLength(5)
    expect(loaded.map((entry) => entry.operationId))
      .toEqual(['y-new', 'z-new', 'b-middle', 'a-old', 'c-unknown'])
    expect(points[0].operationId).toBe('a-old')
  })

  it('NGG-925 keeps operation and undo results with their stack across selection changes', async () => {
    const first = diamondStackFixture()
    const second = linearStackFixture()
    expect(first.id).not.toBe(second.id)
    const operation = stackOperationFixture()
    const other = stackOperationFixture({ id: FOREIGN_OPERATION_ID, stackId: second.id })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([first, second]))
    mockCommands.applyStackRestack.mockResolvedValue(ok(operation))
    const store = useStacksStore()
    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toHaveLength(2)
    expect(await store.applyRestack(repoPath, first, diamondPreviewAllVerdicts())).toBe(true)
    store.selectStack(repoPath, second.id)
    expect(store.stateFor(repoPath).operation).toBeNull()
    mockCommands.applyStackRestack.mockResolvedValue(ok(other))
    expect(await store.applyRestack(repoPath, second, diamondPreviewAllVerdicts())).toBe(true)
    store.selectStack(repoPath, first.id)
    expect(store.stateFor(repoPath).operation).toEqual(operation)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(stackBackupRestoreFixture(operation.id, RESTORED_BRANCHES)))
    expect(await store.restoreBackup(repoPath, operation.id)).toBe(true)
    store.selectStack(repoPath, second.id)
    expect(store.stateFor(repoPath).operation).toEqual(other)
    expect(store.stateFor(repoPath).restore).toBeNull()
    store.selectStack(repoPath, first.id)
    expect(store.stateFor(repoPath).restore?.operationId).toBe(operation.id)
  })

  it('NGG-925 routes a pending restack result to its own stack after selection changes', async () => {
    const first = diamondStackFixture()
    const second = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([first, second]))
    const operation = stackOperationFixture()
    let complete!: (result: ReturnType<typeof ok<typeof operation>>) => void
    mockCommands.applyStackRestack.mockReturnValue(new Promise((resolve) => { complete = resolve }))
    const store = useStacksStore()
    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toHaveLength(2)
    const pending = store.applyRestack(repoPath, first, diamondPreviewAllVerdicts())
    store.selectStack(repoPath, second.id)
    complete(ok(operation))
    expect(await pending).toBe(true)
    expect(store.stateFor(repoPath).operation).toBeNull()
    store.selectStack(repoPath, first.id)
    expect(store.stateFor(repoPath).operation).toEqual(operation)
  })

  it('loads restore points independently of the selected stack and rejects malformed data', async () => {
    const operation = stackOperationFixture()
    const point = {
      operationId: operation.id, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_A_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs,
      status: { kind: 'restorable' },
    }
    const store = useStacksStore()
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([point]))
    await store.loadRestorePoints(repoPath)
    expect(store.stateFor(repoPath).selectedStackId).toBeNull()
    expect(store.stateFor(repoPath).restorePoints).toHaveLength(1)
    expect(store.stateFor(repoPath).restorePointLoadState).toBe('ready')

    mockCommands.listStackRestorePoints.mockResolvedValue(ok([{ ...point, branches: [] }]))
    await store.loadRestorePoints(repoPath)
    expect(store.stateFor(repoPath).restorePointLoadState).toBe('error')
    expect(store.stateFor(repoPath).restorePoints).toHaveLength(0)
  })

  it('keeps newer restore points when an older list request resolves last', async () => {
    const olderPoint: StackRestorePoint = {
      operationId: 'older-operation', stackId: 'older-stack',
      branches: [{ branchName: 'feature/older', targetOid: NODE_A_SHA }],
      writtenAtUnixMs: 100,
      status: { kind: 'restorable' },
    }
    const newerPoint: StackRestorePoint = {
      operationId: 'newer-operation', stackId: 'newer-stack',
      branches: [{ branchName: 'feature/newer', targetOid: NODE_A_SHA }],
      writtenAtUnixMs: 200,
      status: { kind: 'restorable' },
    }
    type RestorePointListResult = ReturnType<typeof ok<StackRestorePoint[]>>
    let resolveOlder!: (result: RestorePointListResult) => void
    let resolveNewer!: (result: RestorePointListResult) => void
    mockCommands.listStackRestorePoints
      .mockReturnValueOnce(new Promise<RestorePointListResult>((resolve) => { resolveOlder = resolve }))
      .mockReturnValueOnce(new Promise<RestorePointListResult>((resolve) => { resolveNewer = resolve }))
    const store = useStacksStore()

    const olderLoad = store.loadRestorePoints(repoPath)
    const newerLoad = store.loadRestorePoints(repoPath)
    resolveNewer(ok([newerPoint]))
    await newerLoad
    resolveOlder(ok([olderPoint]))
    await olderLoad

    const retainedPoints = store.stateFor(repoPath).restorePoints
    expect(retainedPoints).toHaveLength(1)
    expect(retainedPoints.map((point) => point.operationId))
      .toEqual(['newer-operation'])
    expect(store.stateFor(repoPath).restorePointLoadState).toBe('ready')
  })

  it('loads stacks for a repo and selects the first one', async () => {
    const stacks = [diamondStackFixture(), linearStackFixture()]
    expect(new Set(stacks.map((stack) => stack.id)).size).toBe(stacks.length)
    mockCommands.listStacksForRepository.mockResolvedValue(listing(stacks))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(mockCommands.listStacksForRepository).toHaveBeenCalledWith(repoPath)
    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(store.stateFor(repoPath).stacks).toHaveLength(stacks.length)
    expect(store.selectedStack(repoPath)?.id).toBe(stacks[0].id)
    expect(mutatingCalls()).toBe(0)
  })

  it('keeps valid stacks ready while exposing rejected discovery candidates', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(ok({
      stacks: [stack],
      candidates: [],
      rejected: [{ branchNames: ['huge/a', 'huge/b'], reason: 'stack exceeds the node limit' }],
      discoveryState: 'available',
    }))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(store.stateFor(repoPath).stacks).toHaveLength(1)
    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{
      text: 'stack exceeds the node limit',
      failure: { kind: 'stack-discovery', repository: repoPath },
    }])
  })

  it('adopts a discovered candidate only through the explicit IPC action', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValueOnce(ok({
      stacks: [], candidates: [{ stack, overlappingStackIds: [] }], rejected: [], discoveryState: 'available',
    })).mockResolvedValueOnce(listing([stack]))
    mockCommands.adoptStackCandidate.mockResolvedValue(ok(stack))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toEqual([])
    expect(store.stateFor(repoPath).discoveryCandidates).toHaveLength(1)
    expect(await store.adoptCandidate(repoPath, stack.id, null)).toBe(true)
    expect(mockCommands.adoptStackCandidate).toHaveBeenCalledWith(repoPath, stack.id, null)
    expect(store.selectedStack(repoPath)?.id).toBe(stack.id)
    expect(store.stateFor(repoPath).discoveryCandidates).toEqual([])
  })

  it('drops a late adoption response after a newer stack listing completes', async () => {
    const candidate = diamondStackFixture()
    let finishAdoption: ((value: { status: 'ok'; data: Stack }) => void) | undefined
    mockCommands.listStacksForRepository.mockResolvedValueOnce(ok({
      stacks: [], candidates: [{ stack: candidate, overlappingStackIds: [] }], rejected: [], discoveryState: 'available',
    })).mockResolvedValueOnce(listing([]))
    mockCommands.adoptStackCandidate.mockReturnValueOnce(new Promise<{ status: 'ok'; data: Stack }>(resolve => {
      finishAdoption = resolve
    }))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).discoveryCandidates).toHaveLength(1)
    const pending = store.adoptCandidate(repoPath, candidate.id, null)
    await store.load(repoPath)
    expect(finishAdoption).toBeDefined()
    finishAdoption?.(ok(candidate))
    expect(await pending).toBe(false)
    expect(mockCommands.listStacksForRepository).toHaveBeenCalledTimes(2)
    expect(store.selectedStack(repoPath)).toBeNull()
  })

  it('drops a late adoption reload after a newer stack listing completes', async () => {
    const candidate = diamondStackFixture()
    let finishReload: ((value: ReturnType<typeof listing>) => void) | undefined
    mockCommands.listStacksForRepository.mockResolvedValueOnce(ok({
      stacks: [], candidates: [{ stack: candidate, overlappingStackIds: [] }], rejected: [], discoveryState: 'available',
    })).mockReturnValueOnce(new Promise<ReturnType<typeof listing>>(resolve => { finishReload = resolve }))
      .mockResolvedValueOnce(listing([]))
    mockCommands.adoptStackCandidate.mockResolvedValue(ok(candidate))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).discoveryCandidates).toHaveLength(1)
    const pending = store.adoptCandidate(repoPath, candidate.id, null)
    await vi.waitFor(() => expect(mockCommands.listStacksForRepository).toHaveBeenCalledTimes(2))
    await store.load(repoPath)
    expect(finishReload).toBeDefined()
    finishReload?.(listing([candidate]))
    expect(await pending).toBe(false)
    expect(mockCommands.listStacksForRepository).toHaveBeenCalledTimes(3)
    expect(store.selectedStack(repoPath)).toBeNull()
  })

  it('does not report adoption complete until the adopted stack appears in the listing', async () => {
    const candidate = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValueOnce(ok({
      stacks: [], candidates: [{ stack: candidate, overlappingStackIds: [] }], rejected: [], discoveryState: 'available',
    })).mockResolvedValueOnce(listing([]))
    mockCommands.adoptStackCandidate.mockResolvedValue(ok(candidate))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).discoveryCandidates).toHaveLength(1)
    expect(await store.adoptCandidate(repoPath, candidate.id, null)).toBe(false)
    expect(store.selectedStack(repoPath)).toBeNull()
  })

  it('surfaces a typed load error without mutating state', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(err('boom'))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(store.stateFor(repoPath).loadState).toBe('error')
    expect(store.stateFor(repoPath).loadError?.message).toBe('boom')
    expect(store.stateFor(repoPath).stacks).toEqual([])
  })

  it('dismisses a stack load failure after the same repository loads', async () => {
    mockCommands.listStacksForRepository.mockResolvedValueOnce(err('boom')).mockResolvedValueOnce(listing([]))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(useMessagesStore().items.some(message => message.text === 'boom')).toBe(true)
    await store.load(repoPath)
    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(useMessagesStore().items.some(message => message.text === 'boom')).toBe(false)
  })

  it('clears stale stacks when the repository becomes unavailable', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([stack]))
      .mockResolvedValueOnce(err('repository unavailable'))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toHaveLength(1)
    await store.load(repoPath)

    expect(store.stateFor(repoPath).loadState).toBe('error')
    expect(store.stateFor(repoPath).stacks).toEqual([])
    expect(store.selectedStack(repoPath)).toBeNull()
  })

  it('preserves saved stacks and reports typed discovery unavailability', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(ok({
      stacks: [stack], candidates: [], rejected: [], discoveryState: 'repositoryUnavailable',
    }))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(store.stateFor(repoPath).stacks.length).toBeGreaterThan(0)
    expect(store.stateFor(repoPath).stacks).toEqual([stack])
    expect(store.stateFor(repoPath).selectedStackId).toBe(stack.id)
    expect(store.stateFor(repoPath).discoveryState).toBe('repositoryUnavailable')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{
      text: STACK_COPY.discoveryRepositoryUnavailable,
      failure: { kind: 'stack-discovery', repository: repoPath },
    }])
  })

  it.each([repoPath, `${repoPath}/worktree`])('classifies a removed repository or worktree at %s before requesting its stack revision', async path => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(ok({
      stacks: [stack], candidates: [], rejected: [], discoveryState: 'repositoryUnavailable',
    }))
    mockCommands.stackRevision.mockResolvedValue(err('repository unavailable'))
    const store = useStacksStore()

    await store.reload(path)

    expect(mockCommands.listStacksForRepository).toHaveBeenCalledOnce()
    expect(mockCommands.listStacksForRepository).toHaveBeenCalledWith(path)
    expect(mockCommands.stackRevision).not.toHaveBeenCalled()
    expect(mockCommands.getWorktreeOverlaps).not.toHaveBeenCalled()
    expect(store.stateFor(path).loadState).toBe('ready')
    expect(store.stateFor(path).loadError).toBeNull()
    expect(store.stateFor(path).discoveryState).toBe('repositoryUnavailable')
    expect(store.stateFor(path).stacks).toEqual([stack])
  })

  it.each(['repository_not_found', 'repository_path_unavailable'])('clears cached stacks when %s makes the repository unavailable', async code => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([stack]))
      .mockResolvedValueOnce({ status: 'error', error: { code, message: 'Repository unavailable' } })
    const store = useStacksStore()
    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toHaveLength(1)
    await store.load(repoPath)
    const state = store.stateFor(repoPath)
    expect(state.repositoryUnavailableError?.code).toBe(code)
    expect(state.stacks).toEqual([])
    expect(state.selectedStackId).toBe(stack.id)
  })

  it.each(['repository_not_in_session', 'transport_repository_not_found',
    'repository_endpoint_unsupported'])('does not classify %s as repository loss', async code => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([stack]))
      .mockResolvedValueOnce({ status: 'error', error: { code, message: 'Repository unavailable' } })
    const store = useStacksStore()
    await store.load(repoPath)
    expect(store.stateFor(repoPath).selectedStackId).toBe(stack.id)
    await store.load(repoPath)
    const state = store.stateFor(repoPath)
    expect(state.loadError?.code).toBe(code)
    expect(state.repositoryUnavailableError).toBeNull()
    expect(state.stacks).toEqual([])
    expect(state.selectedStackId).toBeNull()
  })

  it('rejects a malformed stack list instead of storing it', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([{ id: 'broken' }]))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(store.stateFor(repoPath).loadState).toBe('error')
    expect(store.stateFor(repoPath).stacks).toEqual([])
  })

  it('rejects a listing without discovery state as a validation failure', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(ok({ stacks: [stack], candidates: [], rejected: [] }))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(store.stateFor(repoPath).loadState).toBe('error')
    expect(store.stateFor(repoPath).loadError?.code).toBe('validation')
    expect(store.stateFor(repoPath).discoveryState).toBe('repositoryUnavailable')
    expect(store.stateFor(repoPath).stacks).toEqual([])
    expect(store.selectedStack(repoPath)).toBeNull()
    expect(mutatingCalls()).toBe(0)
  })

  it('never calls a mutating IPC command before the single restack confirm, then applies exactly once', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(stackOperationFixture()))
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const store = useStacksStore()

    expect(await store.previewRestack(repoPath, stack)).toBe(true)
    expect(store.stateFor(repoPath).preview).toEqual(preview)
    expect(mutatingCalls()).toBe(0)

    expect(await store.applyRestack(repoPath, stack, preview)).toBe(true)
    expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(1)
    expect(mutatingCalls()).toBe(1)
    expect(store.stateFor(repoPath).operation?.id).toBe(stackOperationFixture().id)
    expect(store.stateFor(repoPath).preview).toBeNull()
  })

  it('previewSubmission loads the preview without calling confirmStackSubmission', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const store = useStacksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    mockCommands.previewStackSubmission.mockResolvedValue(ok(preview))

    expect(await store.previewSubmission(repoPath, stack)).toBe(true)

    expect(mockCommands.previewStackSubmission).toHaveBeenCalledWith({ repoPath, stackId: stack.id, rootBranch: null })
    expect(store.stateFor(repoPath).submissionPreview).toEqual(preview)
    expect(mockCommands.confirmStackSubmission).not.toHaveBeenCalled()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('tracks full-stack and subtree preview identities and abandons a superseded generation', async () => {
    const stack = diamondStackFixture()
    const full = submissionPreviewFixture(stack)
    const subtree = { ...submissionPreviewFixture(stack), rootBranch: 'feature/a' }
    const store = useStacksStore()
    const tasks = useBackgroundTasksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    let releaseFull: ((value: unknown) => void) | undefined
    let releaseSubtree: ((value: unknown) => void) | undefined
    mockCommands.previewStackSubmission
      .mockImplementationOnce(() => new Promise((resolve) => { releaseFull = resolve }))
      .mockImplementationOnce(() => new Promise((resolve) => { releaseSubtree = resolve }))

    const fullRequest = store.previewSubmission(repoPath, stack)
    const fullTask = tasks.tasks[0]
    expect(fullTask?.kind).toBe('stack-submission-preview')
    expect(fullTask?.identityKey).toBe(JSON.stringify([repoPath, stack.id, null]))

    const subtreeRequest = store.previewSubmission(repoPath, stack, 'feature/a')
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.identityKey).toBe(JSON.stringify([repoPath, stack.id, 'feature/a']))
    releaseFull?.(ok(full))
    expect(await fullRequest).toBe(false)
    releaseSubtree?.(ok(subtree))

    expect(await subtreeRequest).toBe(true)
    expect(store.stateFor(repoPath).submissionPreview).toEqual(subtree)
    expect(await store.confirmSubmission(repoPath, full)).toBe(false)
    expect(mockCommands.confirmStackSubmission).not.toHaveBeenCalled()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('cancels the identified submission preview task and rejects its late result', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const store = useStacksStore()
    const tasks = useBackgroundTasksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    let release: ((value: unknown) => void) | undefined
    mockCommands.previewStackSubmission.mockImplementation(() => new Promise((resolve) => { release = resolve }))

    const pending = store.previewSubmission(repoPath, stack, 'feature/a')
    const task = tasks.tasks[0]
    expect(task?.identityKey).toBe(JSON.stringify([repoPath, stack.id, 'feature/a']))
    if (task !== undefined) tasks.cancel(task.id)
    release?.(ok({ ...preview, rootBranch: 'feature/a' }))

    expect(await pending).toBe(false)
    expect(store.stateFor(repoPath).submissionPreviewState).toBe('idle')
    expect(tasks.tasks).toHaveLength(0)
  })

  it('keeps submission preview errors in Messages and records the Background failure', async () => {
    const stack = diamondStackFixture()
    const error: IpcError = { code: 'provider', message: 'Provider unavailable' }
    const store = useStacksStore()
    const tasks = useBackgroundTasksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    mockCommands.previewStackSubmission.mockResolvedValue({ status: 'error', error })

    expect(await store.previewSubmission(repoPath, stack, 'feature/a')).toBe(false)

    expect(tasks.failures).toMatchObject([{ kind: 'stack-submission-preview', message: error.message }])
    expect(useMessagesStore().items).toMatchObject([{ source: STACK_COPY.submissionPreviewHeading, text: error.message }])
  })

  it('confirmSubmission sends exactly the previewed plan once', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const store = useStacksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    mockCommands.previewStackSubmission.mockResolvedValue(ok(preview))
    mockCommands.confirmStackSubmission.mockResolvedValue(ok(submissionReceiptFixture()))
    await store.previewSubmission(repoPath, stack)
    const renderedPreview = store.stateFor(repoPath).submissionPreview as StackSubmissionPreview

    expect(await store.confirmSubmission(repoPath, renderedPreview)).toBe(true)

    expect(mockCommands.confirmStackSubmission).toHaveBeenCalledTimes(1)
    expect(mockCommands.confirmStackSubmission).toHaveBeenCalledWith(
      { repoPath, preview: renderedPreview },
      expect.objectContaining({ queryKey: expect.any(String), sequence: expect.any(Number) }),
    )
    expect(store.stateFor(repoPath).submissionReceipt).toEqual(submissionReceiptFixture())
    expect(store.stateFor(repoPath).submissionPreview).toBeNull()
  })

  it('does not replay a submission after a busy response', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const stack = diamondStackFixture()
      const store = useStacksStore()
      store.repoState(repoPath).selectedStackId = stack.id
      mockCommands.previewStackSubmission.mockResolvedValue(ok(submissionPreviewFixture(stack)))
      mockCommands.confirmStackSubmission.mockResolvedValueOnce({ status: 'error', error: {
        code: 'scheduler_saturated', message: 'Scheduler busy',
      } }).mockResolvedValue(err('A second submission was issued'))
      expect(await store.previewSubmission(repoPath, stack)).toBe(true)
      const preview = store.stateFor(repoPath).submissionPreview as StackSubmissionPreview

      const submitted = store.confirmSubmission(repoPath, preview)
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(await submitted).toBe(false)
      expect(mockCommands.confirmStackSubmission).toHaveBeenCalledOnce()
      expect(mockCommands.confirmStackSubmission.mock.calls[0]?.[1]).toMatchObject({ sequence: 1 })
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('reuses a submission query key with increasing sequences', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const store = useStacksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    mockCommands.previewStackSubmission.mockResolvedValue(ok(preview))
    mockCommands.confirmStackSubmission.mockResolvedValue(ok(submissionReceiptFixture()))

    expect(await store.previewSubmission(repoPath, stack)).toBe(true)
    const firstPreview = store.stateFor(repoPath).submissionPreview as StackSubmissionPreview
    expect(await store.confirmSubmission(repoPath, firstPreview)).toBe(true)
    expect(await store.previewSubmission(repoPath, stack)).toBe(true)
    const secondPreview = store.stateFor(repoPath).submissionPreview as StackSubmissionPreview
    expect(await store.confirmSubmission(repoPath, secondPreview)).toBe(true)

    const first = mockCommands.confirmStackSubmission.mock.calls[0]?.[1]
    const second = mockCommands.confirmStackSubmission.mock.calls[1]?.[1]
    expect(first?.queryKey).toBe(second?.queryKey)
    expect(second?.sequence).toBe(first.sequence + 1)
  })

  it('accepts rejected receipts carrying provider bindings', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const receipt = rejectedSubmissionReceiptFixture()
    const store = useStacksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    mockCommands.previewStackSubmission.mockResolvedValue(ok(preview))
    mockCommands.confirmStackSubmission.mockResolvedValue(ok(receipt))
    await store.previewSubmission(repoPath, stack)
    const renderedPreview = store.stateFor(repoPath).submissionPreview as StackSubmissionPreview

    expect(await store.confirmSubmission(repoPath, renderedPreview)).toBe(true)
    expect(store.stateFor(repoPath).submissionReceipt).toEqual(receipt)
    expect(useMessagesStore().items).toMatchObject([{ identity: { kind: 'stack-submission' },
      text: STACK_COPY.submissionRejected, detail: JSON.stringify(receipt.outcome) }])
  })

  it('applyRestack never previews or confirms a submission', async () => {
    const stack = diamondStackFixture()
    mockCommands.applyStackRestack.mockResolvedValue(ok(stackOperationFixture()))
    const store = useStacksStore()

    expect(await store.applyRestack(repoPath, stack, diamondPreviewAllVerdicts())).toBe(true)

    expect(mockCommands.previewStackSubmission).not.toHaveBeenCalled()
    expect(mockCommands.confirmStackSubmission).not.toHaveBeenCalled()
  })

  it('does not replay a restack after a busy response', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const stack = diamondStackFixture()
      const store = useStacksStore()
      mockCommands.applyStackRestack.mockResolvedValueOnce({ status: 'error', error: {
        code: 'scheduler_saturated', message: 'Restore point lookup busy',
      } }).mockResolvedValue(err('A second restack was issued'))

      const applied = store.applyRestack(repoPath, stack, diamondPreviewAllVerdicts())
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(await applied).toBe(false)
      expect(mockCommands.applyStackRestack).toHaveBeenCalledOnce()
      expect(mockCommands.applyStackRestack.mock.calls[0]?.[3]).toMatchObject({ sequence: 1 })
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('confirmSubmission refuses while another submission is in flight', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const store = useStacksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    mockCommands.previewStackSubmission.mockResolvedValue(ok(preview))
    let release: ((value: unknown) => void) | undefined
    mockCommands.confirmStackSubmission.mockImplementation(() => new Promise((resolve) => { release = resolve }))
    await store.previewSubmission(repoPath, stack)
    const renderedPreview = store.stateFor(repoPath).submissionPreview as StackSubmissionPreview

    const first = store.confirmSubmission(repoPath, renderedPreview)
    expect(store.stateFor(repoPath).submissionBusy).toBe(true)
    expect(await store.confirmSubmission(repoPath, renderedPreview)).toBe(false)
    expect(mockCommands.confirmStackSubmission).toHaveBeenCalledTimes(1)
    release?.(ok(submissionReceiptFixture()))
    expect(await first).toBe(true)
  })

  it('discards a stale submission preview after cancellation', async () => {
    const stack = diamondStackFixture()
    const preview = submissionPreviewFixture(stack)
    const store = useStacksStore()
    store.repoState(repoPath).selectedStackId = stack.id
    let release: ((value: unknown) => void) | undefined
    mockCommands.previewStackSubmission.mockImplementation(() => new Promise((resolve) => { release = resolve }))

    const pending = store.previewSubmission(repoPath, stack)
    store.cancelSubmissionPreview(repoPath)
    release?.(ok(preview))

    expect(await pending).toBe(false)
    expect(store.stateFor(repoPath).submissionPreview).toBeNull()
    expect(store.stateFor(repoPath).submissionPreviewState).toBe('idle')
  })

  it('carries every declared verdict through one preview payload', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    const store = useStacksStore()

    await store.previewRestack(repoPath, stack)

    const verdicts = new Set(store.stateFor(repoPath).preview?.nodes.map((node) => node.verdict))
    const declaredVerdicts = Object.keys(STACK_NODE_VERDICT_LABELS) as StackNodePreviewVerdict[]
    expect(verdicts.size).toBe(declaredVerdicts.length)
    declaredVerdicts.forEach((verdict) => { expect(verdicts.has(verdict)).toBe(true) })
  })

  it('discards a stale preview response when a newer preview was requested', async () => {
    const stack = diamondStackFixture()
    const stale = diamondPreviewAllVerdicts()
    const fresh = diamondPreviewAllVerdicts()
    fresh.nodes = [fresh.nodes[0]]
    let releaseStale: ((value: unknown) => void) | undefined
    mockCommands.previewStackRestack
      .mockImplementationOnce(() => new Promise((resolve) => { releaseStale = resolve }))
      .mockResolvedValueOnce(ok(fresh))
    const store = useStacksStore()

    const stalePromise = store.previewRestack(repoPath, stack)
    expect(await store.previewRestack(repoPath, stack)).toBe(true)
    expect(releaseStale).not.toBeNull()
    releaseStale?.(ok(stale))

    expect(await stalePromise).toBe(false)
    expect(store.stateFor(repoPath).preview?.nodes).toHaveLength(fresh.nodes.length)
    expect(fresh.nodes.length).toBeLessThan(stale.nodes.length)
  })

  it('clears the preview and reports typed copy when the core refuses a stale preview', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(refused('restackPreviewStale'))
    const store = useStacksStore()

    await store.previewRestack(repoPath, stack)
    expect(await store.applyRestack(repoPath, stack, preview)).toBe(false)

    expect(useMessagesStore().items.find(message => message.key === `stack:${repoPath}:apply`)?.text).toBe(STACK_REFUSAL_COPY.restackPreviewStale)
    expect(store.stateFor(repoPath).preview).toBeNull()
  })

  it('waits for an occupied worktree during a user-requested restack', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const refusal = 'worktree occupied by agent reviewer on task NGG-1964'
      const stack = diamondStackFixture()
      mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
      mockCommands.applyStackRestack.mockResolvedValueOnce({ status: 'error', error: {
        code: 'worktree_occupied_by_agent', message: refusal,
      } }).mockResolvedValue(ok(stackOperationFixture()))
      const store = useStacksStore()
      const result = store.applyRestack(repoPath, stack, diamondPreviewAllVerdicts())
      await vi.advanceTimersByTimeAsync(0)
      expect(mockCommands.applyStackRestack).toHaveBeenCalledOnce()
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(await result).toBe(true)
      expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(2)
      expect(store.stateFor(repoPath).operation?.id).toBe(stackOperationFixture().id)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('drives continue/skip/abort through the paused operation and refreshes state', async () => {
    const pause = stackPause('feature/c')
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    mockCommands.continueStackRestack.mockResolvedValue(ok(stackOperationFixture()))
    mockCommands.skipStackRestackNode.mockResolvedValue(ok(pausedStackOperationFixture([pause])))
    mockCommands.abortStackRestack.mockResolvedValue(ok(stackOperationFixture({ state: { kind: 'aborted' } })))
    const store = useStacksStore()

    await store.continueNode(repoPath, stackOperationFixture().id, pause.branchName)
    expect(mockCommands.continueStackRestack).toHaveBeenCalledTimes(1)

    await store.skipNode(repoPath, stackOperationFixture().id, pause.branchName)
    const pauses = store.pausesFor(store.stateFor(repoPath).operation)
    expect(pauses).toHaveLength(1)
    expect(pauses[0].conflictedPaths.length).toBeGreaterThan(0)

    await store.abortOperation(repoPath, stackOperationFixture().id)
    expect(store.stateFor(repoPath).operation?.state.kind).toBe('aborted')
    expect(mockCommands.listStackRestorePoints).toHaveBeenCalledTimes(3)
  })

  it('clears a preview built mid-operation once continue moves the tip', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const pause = stackPause('feature/c')
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.continueStackRestack.mockResolvedValue(ok(stackOperationFixture()))
    const store = useStacksStore()

    await store.previewRestack(repoPath, stack)
    expect(store.stateFor(repoPath).preview).toEqual(preview)
    expect(store.stateFor(repoPath).preview?.nodes.length).toBeGreaterThan(0)

    expect(await store.continueNode(repoPath, stackOperationFixture().id, pause.branchName)).toBe(true)

    expect(store.stateFor(repoPath).preview).toBeNull()
    expect(store.stateFor(repoPath).previewState).toBe('idle')
  })

  it('refuses a second operation step while one is still in flight', async () => {
    const pause = stackPause('feature/c')
    let release: ((value: unknown) => void) | undefined
    mockCommands.continueStackRestack.mockImplementation(() => new Promise((resolve) => { release = resolve }))
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    const store = useStacksStore()

    const first = store.continueNode(repoPath, stackOperationFixture().id, pause.branchName)
    expect(await store.continueNode(repoPath, stackOperationFixture().id, pause.branchName)).toBe(false)
    expect(release).not.toBeNull()
    release?.(ok(stackOperationFixture()))
    expect(await first).toBe(true)
    expect(mockCommands.continueStackRestack).toHaveBeenCalledTimes(1)
  })

  it('opens the restack preview on a detected upstream merge and never applies on its own', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const probes = stackUpstreamMergeProbes(stack, liveTips([stack]))
    expect(probes.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))

    const banner = store.stateFor(repoPath).upstreamMergeBanner
    expect(banner).not.toBeNull()
    expect(banner?.stackId).toBe(stack.id)
    expect(banner?.newBaseBranch).toBe(probes[0].upstreamBranch)
    expect(banner?.edge.childBranch).toBe(probes[0].edge.childBranch)
    expect(banner?.edge.parentBranch).toBe(probes[0].edge.parentBranch)
    expect(banner?.edge.parentBranch).not.toBe(banner?.newBaseBranch)
    expect(banner?.detection.kind).toBe(mergedDetectionFixture().kind)
    expect(mutatingCalls()).toBe(0)

    expect(await store.openUpstreamMergePreview(repoPath, stack.id)).toBe(true)
    expect(store.stateFor(repoPath).preview).toEqual(preview)
    expect(mutatingCalls()).toBe(0)

    store.dismissUpstreamMergeBanner(repoPath)
    expect(store.stateFor(repoPath).upstreamMergeBanner).toBeNull()
  })

  it('keeps the partially merged verdict on the banner instead of reporting a full merge', async () => {
    const stack = diamondStackFixture()
    const detection = partiallyMergedDetectionFixture()
    expect(detection.kind).toBe('partiallyMerged')
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(detection))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))

    const banner = store.stateFor(repoPath).upstreamMergeBanner
    expect(banner?.detection).toEqual(detection)
    expect(store.stateFor(repoPath).upstreamMergeError).toBeNull()
    expect(upstreamMergeReparentOffered(banner)).toBe(false)
    expect(await store.reparentOntoMergedUpstream(repoPath)).toBe(false)
    expect(mockCommands.reparentStackOntoMergedUpstream).not.toHaveBeenCalled()
    expect(mutatingCalls()).toBe(0)
  })

  it('reparents onto the merged upstream with the tip recorded before the parent branch was deleted', async () => {
    const stack = diamondStackFixture()
    const tips = deletedParentTips(stack)
    expect(tips.has(DELETED_PARENT_BRANCH)).toBe(false)
    expect([...tips.values()]).not.toContain(NODE_A_SHA)

    const probes = stackUpstreamMergeProbes(stack, tips)
    expect(probes.length).toBeGreaterThan(0)
    const probe = probes[0]
    expect(probe.edge.parentBranch).toBe(DELETED_PARENT_BRANCH)
    expect(probe.parentTipOid).toBe(NODE_A_SHA)

    const reparented = stackEdge(probe.edge.childBranch, probe.upstreamBranch, probe.edge.forkOid)
    const persisted = { ...stack, edges: stack.edges.map((edge) => edge === probe.edge ? reparented : edge) }
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))
    mockCommands.reparentStackOntoMergedUpstream.mockResolvedValue(ok(persisted))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, tips)
    expect(upstreamMergeReparentOffered(store.stateFor(repoPath).upstreamMergeBanner)).toBe(true)

    const callsBefore = Object.values(mockCommands).reduce((count, command) => count + command.mock.calls.length, 0)
    expect(callsBefore).toBeGreaterThan(0)
    expect(await store.reparentOntoMergedUpstream(repoPath)).toBe(true)
    const callsAfter = Object.values(mockCommands).reduce((count, command) => count + command.mock.calls.length, 0)
    expect(callsAfter - callsBefore).toBe(1)

    expect(mockCommands.reparentStackOntoMergedUpstream).toHaveBeenCalledTimes(1)
    expect(mockCommands.reparentStackOntoMergedUpstream).toHaveBeenCalledWith(
      repoPath, stack.id, probe.edge, probe.upstreamBranch, NODE_A_SHA, mergedDetectionFixture(),
    )
    expect(mutatingCalls()).toBe(1)
    expect(mockCommands.listStacksForRepository).toHaveBeenCalledTimes(1)
    const written = store.stateFor(repoPath).stacks.find((candidate) => candidate.id === stack.id) as Stack
    expect(written).toEqual(persisted)
    expect(written.edges).toHaveLength(stack.edges.length)
    expect(written.edges).toContainEqual(reparented)
    expect(written.edges).not.toContainEqual(probe.edge)
    expect(store.stateFor(repoPath).upstreamMergeBanner).toBeNull()
    expect(store.stateFor(repoPath).upstreamMergeReparentedEdge).toEqual(reparented)
  })

  it('persists nothing when the engine refuses the reparent and keeps the banner standing', async () => {
    const stack = diamondStackFixture()
    const tips = deletedParentTips(stack)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))
    mockCommands.reparentStackOntoMergedUpstream.mockResolvedValue(reparentRefused('reparentParentBranchGoneUnmerged'))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, tips)

    expect(await store.reparentOntoMergedUpstream(repoPath)).toBe(false)

    expect(store.stateFor(repoPath).upstreamMergeBanner).not.toBeNull()
    expect(store.stateFor(repoPath).upstreamMergeReparentedEdge).toBeNull()
    expect(useMessagesStore().items.find(message => message.key.startsWith('stack-reparent:'))?.detail).toBe(STACK_REFUSAL_COPY.reparentParentBranchGoneUnmerged)
  })

  it('refuses an edge the engine did not reparent onto the announced new base', async () => {
    const stack = diamondStackFixture()
    const tips = deletedParentTips(stack)
    const probe = stackUpstreamMergeProbes(stack, tips)[0]
    const wrongBase = stackEdge(probe.edge.childBranch, probe.edge.parentBranch, probe.edge.forkOid)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))
    mockCommands.reparentStackOntoMergedUpstream.mockResolvedValue(ok({ ...stack, edges: [wrongBase] }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, tips)

    expect(await store.reparentOntoMergedUpstream(repoPath)).toBe(false)
    expect(useMessagesStore().items.find(message => message.key.startsWith('stack-reparent:'))?.detail).toBe(STACK_COPY.ipcFailed)
  })

  it('rejects an unmodelled merge verdict instead of raising a banner from it', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'mergedByProvider', mergeKind: 'squash', matched: [] }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))

    expect(store.stateFor(repoPath).upstreamMergeBanner).toBeNull()
    expect(store.stateFor(repoPath).upstreamMergeError).not.toBeNull()
  })

  it('selects the banner stack before previewing it, so the preview matches what the panel renders', async () => {
    const stackOne = diamondStackFixture()
    const secondNodeASha = 'd'.repeat(40)
    const secondNodeBSha = 'e'.repeat(40)
    const stackTwo = diamondStackFixture({
      id: 'stack-second',
      nodes: [stackNode('alt/a', secondNodeASha), stackNode('alt/b', secondNodeBSha)],
      edges: [stackEdge('alt/a', 'main', TRUNK_SHA), stackEdge('alt/b', 'alt/a', secondNodeASha)],
    })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stackOne, stackTwo]))
    mockCommands.detectStackMerge.mockImplementation(async (_repoPath: string, parentTipOid: string) =>
      ok(parentTipOid === secondNodeASha ? mergedDetectionFixture() : { kind: 'notMerged' }))
    const preview: StackPreview = {
      stackId: stackTwo.id,
      operationKind: 'restack',
      rootBranch: null,
      nodes: stackTwo.nodes.map((node) => ({ branchName: node.branchName, verdict: 'unchanged', mergeBaseCollapse: null })),
      affectedRefs: stackTwo.nodes.map((node) => ({
        refName: `refs/heads/${node.branchName}`, currentOid: node.tipOid, proposedOid: node.tipOid,
      })),
      beforeEdges: [
        { childBranch: 'alt/a', parentBranch: 'main', primary: true, childOid: secondNodeASha },
        { childBranch: 'alt/b', parentBranch: 'alt/a', primary: true, childOid: secondNodeBSha },
      ],
      afterEdges: [
        { childBranch: 'alt/a', parentBranch: 'main', primary: true, childOid: secondNodeASha },
        { childBranch: 'alt/b', parentBranch: 'alt/a', primary: true, childOid: secondNodeBSha },
      ],
    }
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).selectedStackId).toBe(stackOne.id)

    await store.checkUpstreamMerges(repoPath, liveTips([stackOne, stackTwo]))

    const banner = store.stateFor(repoPath).upstreamMergeBanner
    expect(banner).not.toBeNull()
    expect(banner?.stackId).toBe(stackTwo.id)
    expect(banner?.stackId).not.toBe(store.stateFor(repoPath).selectedStackId)

    const bannerStackId = banner?.stackId ?? ''
    expect(await store.openUpstreamMergePreview(repoPath, bannerStackId)).toBe(true)

    expect(store.stateFor(repoPath).selectedStackId).toBe(stackTwo.id)
    expect(store.selectedStack(repoPath)?.id).toBe(stackTwo.id)
    expect(store.stateFor(repoPath).preview).toEqual(preview)
    expect(mockCommands.previewStackRestack).toHaveBeenCalledWith(repoPath, stackTwo, null)
    expect(mockCommands.previewStackRestack).toHaveBeenCalledTimes(1)
  })

  it('refuses to preview a banner stack that is no longer loaded', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const store = useStacksStore()

    await store.load(repoPath)

    expect(await store.openUpstreamMergePreview(repoPath, 'stack-vanished')).toBe(false)
    expect(mockCommands.previewStackRestack).not.toHaveBeenCalled()
  })

  it('caches a resolved upstream-merge probe across repeated checks instead of re-issuing it', async () => {
    const stack = diamondStackFixture()
    const probes = stackUpstreamMergeProbes(stack, liveTips([stack]))
    expect(probes.length).toBeGreaterThan(1)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'notMerged' }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))
    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)

    await store.checkUpstreamMerges(repoPath, liveTips([stack]))
    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)
  })

  it('re-probes every branch whose live tip moved, even though the recorded stack did not change', async () => {
    const stack = diamondStackFixture()
    const movedTip = 'f'.repeat(40)
    const probes = stackUpstreamMergeProbes(stack, liveTips([stack]))
    const movedProbes = stackUpstreamMergeProbes(stack, liveTips([stack], { 'feature/a': movedTip }))
      .filter((probe) => probe.parentTipOid === movedTip || probe.upstreamTipOid === movedTip)
    expect(probes.length).toBeGreaterThan(1)
    expect(movedProbes.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'notMerged' }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))
    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)

    await store.checkUpstreamMerges(repoPath, liveTips([stack], { 'feature/a': movedTip }))

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length + movedProbes.length)
  })

  it('drops the probe cache after a mutation so the next sweep re-checks every branch', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const probes = stackUpstreamMergeProbes(stack, liveTips([stack]))
    expect(probes.length).toBeGreaterThan(1)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'notMerged' }))
    mockCommands.applyStackRestack.mockResolvedValue(ok(stackOperationFixture()))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))
    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)

    expect(await store.applyRestack(repoPath, stack, preview)).toBe(true)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length * 2)
  })

  it('reports an unfinished fan-out and resumes it on the next sweep instead of stopping silently', async () => {
    const stackCount = 30
    const stacks = Array.from({ length: stackCount }, (_, index) => chainStackFixture(`stack-gen-${index}`, index * 2 + 10))
    const tips = liveTips(stacks)
    const totalProbes = stacks.reduce((total, candidate) => total + stackUpstreamMergeProbes(candidate, tips).length, 0)
    expect(totalProbes).toBeGreaterThan(STACK_UPSTREAM_MERGE_SCAN_LIMIT)
    mockCommands.listStacksForRepository.mockResolvedValue(listing(stacks))
    mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'notMerged' }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, tips)

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(STACK_UPSTREAM_MERGE_SCAN_LIMIT)
    expect(mockCommands.detectStackMerge.mock.calls.length).toBeLessThan(totalProbes)
    expect(store.stateFor(repoPath).upstreamMergeScanIncomplete).toBe(true)

    await store.checkUpstreamMerges(repoPath, tips)

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(totalProbes)
    expect(store.stateFor(repoPath).upstreamMergeScanIncomplete).toBe(false)
  })

  it('surfaces a failed upstream merge check instead of swallowing it', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(err('merge probe failed'))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, liveTips([stack]))

    expect(store.stateFor(repoPath).upstreamMergeBanner).toBeNull()
    expect(store.stateFor(repoPath).upstreamMergeError?.message).toBe('merge probe failed')
  })

  it('retries a failed probe on the next sweep and keeps its error while other probes resolve', async () => {
    const stack = diamondStackFixture()
    const tips = liveTips([stack])
    const probes = stackUpstreamMergeProbes(stack, tips)
    const failingIndex = probes.findIndex((probe) => probe.edge.childBranch === 'feature/join')
    expect(probes.length).toBeGreaterThan(1)
    expect(failingIndex).toBeGreaterThan(-1)
    expect(failingIndex).toBeLessThan(probes.length - 1)
    const failingParentTipOid = probes[failingIndex].parentTipOid
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockImplementation(async (_repoPath: string, parentTipOid: string) =>
      parentTipOid === failingParentTipOid ? err('merge probe failed') : ok({ kind: 'notMerged' }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, tips)

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)
    expect(store.stateFor(repoPath).upstreamMergeError?.message).toBe('merge probe failed')

    await store.checkUpstreamMerges(repoPath, tips)

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length + 1)
    expect(store.stateFor(repoPath).upstreamMergeError?.message).toBe('merge probe failed')
  })

  it('retries an unresolved probe on the next sweep even while an earlier banner is on screen', async () => {
    const stackFail = chainStackFixture('stack-fail', 100)
    const stackMerge = chainStackFixture('stack-merge', 200)
    const tips = liveTips([stackFail, stackMerge])
    const probeFail = stackUpstreamMergeProbes(stackFail, tips)[0]
    const probeMerge = stackUpstreamMergeProbes(stackMerge, tips)[0]
    expect(probeFail).toBeDefined()
    expect(probeMerge).toBeDefined()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stackFail, stackMerge]))
    mockCommands.detectStackMerge.mockImplementation(async (_repoPath: string, parentTipOid: string) =>
      parentTipOid === probeFail.parentTipOid
        ? err('merge probe failed')
        : parentTipOid === probeMerge.parentTipOid
          ? ok(mergedDetectionFixture())
          : ok({ kind: 'notMerged' }))
    const store = useStacksStore()

    await store.load(repoPath)
    await store.checkUpstreamMerges(repoPath, tips)

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(2)
    expect(store.stateFor(repoPath).upstreamMergeError?.message).toBe('merge probe failed')
    const bannerAfterFirstSweep = store.stateFor(repoPath).upstreamMergeBanner
    expect(bannerAfterFirstSweep?.stackId).toBe(stackMerge.id)

    await store.checkUpstreamMerges(repoPath, tips)

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(3)
    expect(store.stateFor(repoPath).upstreamMergeError?.message).toBe('merge probe failed')
    expect(store.stateFor(repoPath).upstreamMergeBanner?.stackId).toBe(stackMerge.id)
  })

  it('detects an importable foreign stack over previewStackImport without a mutating call', async () => {
    const preview: StackImportPreview = graphiteImportPreviewFixture()
    mockCommands.previewStackImport.mockImplementation(async (_repoPath: string, tool: ForeignStackTool) =>
      ok(tool === GRAPHITE_TOOL ? preview : null),
    )
    const store = useStacksStore()

    await store.detectImportable(repoPath)

    const probedTools = mockCommands.previewStackImport.mock.calls.map((call) => call[1])
    expect(probedTools.length).toBeGreaterThan(0)
    expect(probedTools).toContain(GRAPHITE_TOOL)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview })
    expect(mutatingCalls()).toBe(0)
  })

  it('probes all supported tools and skips an imported snapshot before offering the next tool', async () => {
    const imported = graphiteImportPreviewFixture({ snapshot: graphiteSnapshotFixture({ tool: 'ghStack' }) })
    const next = graphiteImportPreviewFixture()
    const stacks = imported.stacks.map((stack) => ({
      ...stack,
      provenance: { kind: 'imported' as const, record: { snapshot: imported.snapshot, importedAtUnixMs: 0 } },
    }))
    expect(stacks.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing(stacks))
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: ForeignStackTool) =>
      ok(tool === 'ghStack' ? imported : tool === GRAPHITE_TOOL ? next : null),
    )
    const store = useStacksStore()
    await store.load(repoPath)
    await store.detectImportable(repoPath)

    expect(mockCommands.previewStackImport).toHaveBeenCalledTimes(3)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview: next })

    const changed = { ...imported, snapshot: { ...imported.snapshot, digest: 'changed-gh-stack' } }
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: ForeignStackTool) =>
      ok(tool === 'ghStack' ? changed : tool === GRAPHITE_TOOL ? next : null),
    )
    await store.detectImportable(repoPath)
    expect(mockCommands.previewStackImport).toHaveBeenCalledTimes(6)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'importable', tool: 'ghStack', preview: changed })
  })

  it('prioritizes an importable tool over an earlier tool with nothing importable', async () => {
    const empty = graphiteImportPreviewFixture({ snapshot: graphiteSnapshotFixture({ tool: 'ghStack' }), stacks: [] })
    const preview = graphiteImportPreviewFixture()
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: ForeignStackTool) =>
      ok(tool === 'ghStack' ? empty : tool === GRAPHITE_TOOL ? preview : null),
    )
    const store = useStacksStore()
    await store.detectImportable(repoPath)
    expect(mockCommands.previewStackImport).toHaveBeenCalledTimes(3)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview })
    expect(store.stateFor(repoPath).pendingImports).toHaveLength(1)
    store.dismissImportOffer(repoPath)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'nothingImportable', tool: 'ghStack', snapshot: empty.snapshot })
  })

  it('advances pending tools on dismissal and retains each dismissed snapshot across detection', async () => {
    const first = graphiteImportPreviewFixture({ snapshot: graphiteSnapshotFixture({ tool: 'ghStack' }) })
    const second = graphiteImportPreviewFixture()
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: ForeignStackTool) =>
      ok(tool === 'ghStack' ? first : tool === GRAPHITE_TOOL ? second : null),
    )
    const store = useStacksStore()
    await store.detectImportable(repoPath)
    expect(store.stateFor(repoPath).pendingImports).toHaveLength(1)
    store.dismissImportOffer(repoPath)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview: second })
    store.dismissImportOffer(repoPath)
    await store.detectImportable(repoPath)
    expect(mockCommands.previewStackImport).toHaveBeenCalledTimes(6)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'none' })
  })

  it('NGG-914 refreshes overlapping membership choices before offering the next import', async () => {
    const first = graphiteImportPreviewFixture({
      snapshot: graphiteSnapshotFixture({ tool: 'ghStack' }), membershipChoices: [],
    })
    const second = graphiteImportPreviewFixture({
      stacks: [linearStackFixture({ id: 'overlapping-graphite-stack' })], membershipChoices: [],
    })
    const sharedBranch = first.stacks[0].nodes[0].branchName
    expect(second.stacks[0].nodes.map((node) => node.branchName)).toContain(sharedBranch)
    const refreshed = {
      ...second,
      membershipChoices: [{
        branchName: sharedBranch, existingStackId: first.stacks[0].id,
        importedStackId: second.stacks[0].id, keep: 'imported' as const,
      }],
    }
    const importedStacks: Stack[] = []
    mockCommands.listStacksForRepository.mockImplementation(async () => listing([...importedStacks]))
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: ForeignStackTool) =>
      ok(tool === 'ghStack' ? first : tool === GRAPHITE_TOOL
        ? importedStacks.length > 0 ? refreshed : second : null),
    )
    mockCommands.confirmStackImport.mockImplementation(async (
      _path: string, tool: ForeignStackTool, preview: StackImportPreview,
      choices: StackImportPreview['membershipChoices'],
    ) => {
      if (tool === GRAPHITE_TOOL) {
        expect(importedStacks.length).toBeGreaterThan(0)
        if (JSON.stringify(choices) !== JSON.stringify(refreshed.membershipChoices)) {
          return { status: 'error', error: {
            code: 'stack', message: 'missing overlap choice',
            refusal: { kind: 'stack', reason: 'foreignMembershipChoiceUnanswered' },
          } }
        }
        expect(preview.membershipChoices).toEqual(refreshed.membershipChoices)
      }
      const outcome = stackImportOutcomeFixture(preview)
      importedStacks.push(...preview.stacks.map((stack) => ({
        ...stack, provenance: { kind: 'imported' as const, record: outcome.record },
      })))
      return ok(outcome)
    })
    const store = useStacksStore()
    await store.detectImportable(repoPath)
    expect(store.stateFor(repoPath).pendingImports).toHaveLength(1)
    expect(await store.confirmImport(repoPath, first, 'ghStack', [])).toBe(true)
    expect(store.stateFor(repoPath).showHandoffNotice).toBe(true)
    const next = store.stateFor(repoPath).importDetection
    expect(next).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview: refreshed })
    if (next.kind !== 'importable') throw new Error('missing refreshed import offer')
    expect(next.preview.membershipChoices).toHaveLength(1)
    expect(await store.confirmImport(repoPath, next.preview, next.tool, next.preview.membershipChoices)).toBe(true)
    expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(2)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'none' })
  })

  it.each(['rejected', 'error', 'malformed'] as const)(
    'NGG-914 preserves a committed import and offers later tools after %s, then retries only detection',
    async (failureKind) => {
      const first = graphiteImportPreviewFixture({ snapshot: graphiteSnapshotFixture({ tool: 'ghStack' }) })
      const second = graphiteImportPreviewFixture()
      expect(second.stacks.length).toBeGreaterThan(0)
      const outcome = stackImportOutcomeFixture(first)
      const imported = first.stacks.map((stack) => ({
        ...stack, provenance: { kind: 'imported' as const, record: outcome.record },
      }))
      expect(imported.length).toBeGreaterThan(0)
      mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: ForeignStackTool) =>
        ok(tool === 'ghStack' ? first : tool === GRAPHITE_TOOL ? second : null),
      )
      mockCommands.confirmStackImport.mockResolvedValue(ok(outcome))
      mockCommands.listStacksForRepository.mockResolvedValue(listing(imported))
      const store = useStacksStore()
      await store.detectImportable(repoPath)
      expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'importable', tool: 'ghStack', preview: first })
      expect(store.stateFor(repoPath).pendingImports).toHaveLength(1)
      const failure = { code: 'ipc', message: 'foreign detection unavailable' }
      if (failureKind === 'rejected') mockCommands.previewStackImport.mockRejectedValueOnce(failure)
      else if (failureKind === 'error') mockCommands.previewStackImport.mockResolvedValueOnce({ status: 'error', error: failure })
      else mockCommands.previewStackImport.mockResolvedValueOnce(ok({ invalid: true }))

      expect(await store.confirmImport(repoPath, first, 'ghStack', first.membershipChoices)).toBe(true)

      const state = store.stateFor(repoPath)
      expect(state.stacks).toEqual(imported)
      expect(state.showHandoffNotice).toBe(true)
      expect(state.handoffTool).toBe('ghStack')
      expect(outcome.verificationIssues.length).toBeGreaterThan(0)
      expect(useMessagesStore().items.filter(message => message.key.startsWith('stack-import-verification:'))).toHaveLength(outcome.verificationIssues.length)
      expect(state.importBusy).toBe(false)
      expect(state.importDetectionError).toEqual(failureKind === 'malformed'
        ? { code: 'ipc', message: STACK_COPY.ipcFailed } : failure)
      expect(state.importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview: second })
      expect(state.pendingImports).toHaveLength(0)
      expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
      expect(mockCommands.previewStackImport.mock.calls).toEqual([
        [repoPath, 'ghStack'], [repoPath, GRAPHITE_TOOL], [repoPath, 'gitButler'],
        [repoPath, 'ghStack'], [repoPath, GRAPHITE_TOOL], [repoPath, 'gitButler'],
      ])

      await store.detectImportable(repoPath)

      expect(state.importDetectionError).toBeNull()
      expect(state.importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview: second })
      expect(mockCommands.previewStackImport).toHaveBeenCalledTimes(9)
      expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
      expect(mutatingCalls()).toBe(1)
    },
  )

  it('imports a detected foreign stack with no mutating call before confirm, then one confirmStackImport carrying the submitted selection', async () => {
    const preview: StackImportPreview = graphiteImportPreviewFixture()
    expect(preview.stacks.length).toBeGreaterThan(1)
    expect(preview.membershipChoices.length).toBeGreaterThan(0)
    const detection: ForeignStackDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const source: StackForeignStackSource = { detect: vi.fn(async () => [detection]) }
    const choices = preview.membershipChoices.map((choice) => ({ ...choice, keep: 'existing' as const }))
    expect(choices.every((choice) => choice.keep === 'existing')).toBe(true)
    mockCommands.confirmStackImport.mockResolvedValue(ok(stackImportOutcomeFixture(preview)))
    mockCommands.listStacksForRepository.mockResolvedValue(listing(preview.stacks))
    const store = useStacksStore()

    await store.detectImportable(repoPath, source)
    expect(store.stateFor(repoPath).importDetection).toEqual(detection)
    expect(mutatingCalls()).toBe(0)

    expect(await store.confirmImport(repoPath, preview, GRAPHITE_TOOL, choices)).toBe(true)
    expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
    expect(mockCommands.confirmStackImport).toHaveBeenCalledWith(repoPath, GRAPHITE_TOOL, preview, choices)
    expect(mutatingCalls()).toBe(1)
    expect(store.stateFor(repoPath).showHandoffNotice).toBe(true)
    expect(store.stateFor(repoPath).handoffTool).toBe(GRAPHITE_TOOL)
    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'none' })
  })

  it('records unsupported Graphite fields in the message centre without an inline offer', async () => {
    const detail = "Graphite stack metadata version '.graphite_pr_info.prInfos[0].prNumber' is not importable by this version"
    const pinia = createPinia()
    setActivePinia(pinia)
    const messages = useMessagesStore(pinia)
    const source: StackForeignStackSource = {
      detect: vi.fn(async (): Promise<ForeignStackProbeResult[]> => {
        setActivePinia(createPinia())
        return [{ kind: 'unsupportedVersion', tool: GRAPHITE_TOOL, detail }]
      }),
    }
    const store = useStacksStore(pinia)

    await store.detectImportable(repoPath, source)

    expect(store.stateFor(repoPath).importDetection).toEqual({ kind: 'none' })
    expect(store.stateFor(repoPath).pendingImports).toHaveLength(0)
    expect(messages.items.some((item) => item.detail === detail && item.identity.kind === 'stack-import')).toBe(true)

    await store.detectImportable(repoPath, {
      detect: async () => [{ kind: 'importable', tool: GRAPHITE_TOOL, preview: graphiteImportPreviewFixture() }],
    })
    expect(messages.items.some((item) => item.detail === detail)).toBe(false)
  })

  it('surfaces a typed membership refusal for a selection the preview never offered', async () => {
    const preview = graphiteImportPreviewFixture()
    expect(preview.membershipChoices.length).toBeGreaterThan(0)
    const staleChoices = preview.membershipChoices.map((choice) => ({
      ...choice,
      branchName: `${choice.branchName}-moved`,
    }))
    expect(staleChoices.every((choice) =>
      !preview.membershipChoices.some((offered) => offered.branchName === choice.branchName),
    )).toBe(true)
    mockCommands.confirmStackImport.mockResolvedValue(refused('foreignMembershipChoiceUnoffered'))
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const store = useStacksStore()

    expect(await store.confirmImport(repoPath, preview, GRAPHITE_TOOL, staleChoices)).toBe(false)

    expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
    expect(mutatingCalls()).toBe(1)
    expect(store.stateFor(repoPath).showHandoffNotice).toBe(false)
    expect(useMessagesStore().items.find(message => message.key === `stack:${repoPath}:import`)?.text).toBe(STACK_REFUSAL_COPY.foreignMembershipChoiceUnoffered)
  })

  it('re-offers a dismissed import only when the foreign snapshot digest changed', async () => {
    const first = graphiteImportPreviewFixture()
    const changed = graphiteImportPreviewFixture({ snapshot: graphiteSnapshotFixture({ digest: 'digest-graphite-2' }) })
    expect(changed.snapshot.digest).not.toBe(first.snapshot.digest)
    const detections: ForeignStackDetection[] = [
      { kind: 'importable', tool: GRAPHITE_TOOL, preview: first },
      { kind: 'importable', tool: GRAPHITE_TOOL, preview: first },
      { kind: 'importable', tool: GRAPHITE_TOOL, preview: changed },
    ]
    let index = 0
    const source: StackForeignStackSource = { detect: vi.fn(async () => [detections[index++]]) }
    const store = useStacksStore()

    await store.detectImportable(repoPath, source)
    store.dismissImportOffer(repoPath)
    await store.detectImportable(repoPath, source)
    expect(store.stateFor(repoPath).importReoffered).toBe(false)

    await store.detectImportable(repoPath, source)
    expect(store.stateFor(repoPath).importReoffered).toBe(true)
    expect(store.stateFor(repoPath).importDetection).toEqual(detections[2])
    expect(mutatingCalls()).toBe(0)
  })

  it('rejects a restore payload that does not belong to the operation it was asked to undo', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const operation = stackOperationFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(operation))
    const store = useStacksStore()

    expect(await store.applyRestack(repoPath, stack, preview)).toBe(true)
    expect(store.stateFor(repoPath).operation?.id).toBe(operation.id)

    const foreignOperation = stackBackupRestoreFixture(FOREIGN_OPERATION_ID, RESTORED_BRANCHES)
    expect(foreignOperation.operationId).not.toBe(operation.id)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(foreignOperation))
    expect(await store.restoreBackup(repoPath, operation.id)).toBe(false)
    expect(store.stateFor(repoPath).restore).toBeNull()
    expect(store.stateFor(repoPath).restoreError).not.toBeNull()

    const foreignStack = { ...stackBackupRestoreFixture(operation.id, RESTORED_BRANCHES), stackId: linearStackFixture().id }
    expect(foreignStack.stackId).not.toBe(operation.stackId)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(foreignStack))
    expect(await store.restoreBackup(repoPath, operation.id)).toBe(false)
    expect(store.stateFor(repoPath).restore).toBeNull()

    const correlated = stackBackupRestoreFixture(operation.id, RESTORED_BRANCHES)
    expect(correlated.stackId).toBe(operation.stackId)
    expect(correlated.restoredRefs).toHaveLength(RESTORED_BRANCHES.length)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(correlated))
    expect(await store.restoreBackup(repoPath, operation.id)).toBe(true)
    expect(store.stateFor(repoPath).restore?.restoredRefs).toHaveLength(RESTORED_BRANCHES.length)
    expect(store.stateFor(repoPath).restoreError).toBeNull()
    expect(mockCommands.listStackRestorePoints).toHaveBeenCalledTimes(2)
  })

  // see NGG-426: the refresh is the way out of a half-applied restore, so it
  // must correlate to the operation it claims and clear the stale refusal.
  it('records a stale-checkout refresh and clears the refusal it answers', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const operation = stackOperationFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(operation))
    const store = useStacksStore()

    expect(await store.applyRestack(repoPath, stack, preview)).toBe(true)

    mockCommands.restoreStackBackup.mockResolvedValue(refused('checkedOutBranchStale'))
    expect(await store.restoreBackup(repoPath, operation.id)).toBe(false)
    expect(isStaleCheckoutRefusal(store.stateFor(repoPath).restoreError)).toBe(true)

    const refresh = stackCheckoutRefreshFixture(operation.id, STALE_CHECKOUT_BRANCHES)
    expect(refresh.refreshedCheckouts).toHaveLength(EXPECTED_STALE_CHECKOUT_COUNT)
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ok(refresh))
    const reloadSequence: string[] = []
    vi.spyOn(store, 'load').mockImplementation(async () => { reloadSequence.push('load') })
    vi.spyOn(store, 'loadRecoveries').mockImplementation(async () => { reloadSequence.push('loadRecoveries') })
    vi.spyOn(store, 'loadRestorePoints').mockImplementation(async () => { reloadSequence.push('loadRestorePoints') })
    vi.spyOn(store, 'afterMutation').mockImplementation(async () => { reloadSequence.push('afterMutation') })
    expect(await store.refreshStaleCheckouts(repoPath, operation.id)).toBe(true)

    expect(reloadSequence).toEqual(['load', 'loadRecoveries', 'loadRestorePoints', 'afterMutation'])
    expect(useMessagesStore().items.find(message => message.key === `stack:checkout-refresh:${repoPath}:${operation.id}`)?.text).toBe(STACK_COPY.refreshCheckoutDone(EXPECTED_STALE_CHECKOUT_COUNT))
    expect(store.stateFor(repoPath).restoreError).toBeNull()
    expect(isStaleCheckoutRefusal(store.stateFor(repoPath).restoreError)).toBe(false)

    mockCommands.restoreStackBackup.mockResolvedValue(ok(stackBackupRestoreFixture(operation.id, RESTORED_BRANCHES)))
    expect(await store.restoreBackup(repoPath, operation.id)).toBe(true)
  })

  it('rejects a refresh payload that does not belong to the operation it was asked to refresh', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const operation = stackOperationFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(operation))
    const store = useStacksStore()

    expect(await store.applyRestack(repoPath, stack, preview)).toBe(true)

    const foreignOperation = stackCheckoutRefreshFixture(FOREIGN_OPERATION_ID, STALE_CHECKOUT_BRANCHES)
    expect(foreignOperation.operationId).not.toBe(operation.id)
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ok(foreignOperation))
    expect(await store.refreshStaleCheckouts(repoPath, operation.id)).toBe(false)
    expect(useMessagesStore().items.some(message => message.key === `stack:${repoPath}:checkout-refresh:${operation.id}`)).toBe(true)

    const foreignStack = { ...stackCheckoutRefreshFixture(operation.id, STALE_CHECKOUT_BRANCHES), stackId: linearStackFixture().id }
    expect(foreignStack.stackId).not.toBe(operation.stackId)
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ok(foreignStack))
    expect(await store.refreshStaleCheckouts(repoPath, operation.id)).toBe(false)
  })

  it('surfaces a refresh refusal and keeps the refusal that asked for it', async () => {
    const operationId = stackOperationFixture().id
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    mockCommands.restoreStackBackup.mockResolvedValue(refused('checkedOutBranchStale'))
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(refused('stackCheckoutRefreshNothingStale'))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(await store.restoreBackup(repoPath, operationId)).toBe(false)
    expect(await store.refreshStaleCheckouts(repoPath, operationId)).toBe(false)

    expect(useMessagesStore().items.find(message => message.key === `stack:${repoPath}:checkout-refresh:${operationId}`)?.text).toBe(STACK_REFUSAL_COPY.stackCheckoutRefreshNothingStale)
    expect(isStaleCheckoutRefusal(store.stateFor(repoPath).restoreError)).toBe(true)
  })

  it('drops the restore result and its refusal when another stack is selected', async () => {
    const stacks = [diamondStackFixture(), linearStackFixture()]
    const operationId = stackOperationFixture().id
    const restore = stackBackupRestoreFixture(operationId, RESTORED_BRANCHES)
    mockCommands.listStacksForRepository.mockResolvedValue(listing(stacks))
    mockCommands.restoreStackBackup.mockResolvedValue(ok(restore))
    const store = useStacksStore()

    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toHaveLength(stacks.length)
    expect(await store.restoreBackup(repoPath, operationId)).toBe(true)
    expect(store.stateFor(repoPath).restore?.restoredRefs).toHaveLength(RESTORED_BRANCHES.length)

    mockCommands.restoreStackBackup.mockResolvedValue(refused('restackRestorePointMissing'))
    expect(await store.restoreBackup(repoPath, operationId)).toBe(false)
    expect(store.stateFor(repoPath).restoreError).not.toBeNull()
    expect(store.stateFor(repoPath).restore).not.toBeNull()

    store.selectStack(repoPath, stacks[1].id)
    expect(store.selectedStack(repoPath)?.id).toBe(stacks[1].id)
    expect(store.stateFor(repoPath).restore).toBeNull()
    expect(store.stateFor(repoPath).restoreError).toBeNull()
  })

  it('clears the restack preview once a backup restore moves tips back', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const operationId = stackOperationFixture().id
    const restore = stackBackupRestoreFixture(operationId, RESTORED_BRANCHES)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.restoreStackBackup.mockResolvedValue(ok(restore))
    const store = useStacksStore()

    await store.previewRestack(repoPath, stack)
    expect(store.stateFor(repoPath).preview).toEqual(preview)
    expect(store.stateFor(repoPath).preview?.nodes.length).toBeGreaterThan(0)

    expect(await store.restoreBackup(repoPath, operationId)).toBe(true)

    expect(store.stateFor(repoPath).preview).toBeNull()
    expect(store.stateFor(repoPath).previewState).toBe('idle')
  })

  it('surfaces a recovery listing failure instead of reporting an empty list', async () => {
    mockCommands.listIncompleteStackOperations.mockResolvedValue(err('recovery listing failed'))
    const store = useStacksStore()

    await store.loadRecoveries(repoPath)

    expect(useMessagesStore().items.find(message => message.key === `stack:${repoPath}:recovery`)?.text).toBe('recovery listing failed')
    expect(store.stateFor(repoPath).incompleteOperations).toEqual([])
  })

  it('keeps incomplete and recoverable operations apart', async () => {
    const incomplete = [pausedStackOperationFixture([stackPause('feature/c')])]
    const recoverable = [stackOperationFixture({ id: 'operation-recoverable', state: { kind: 'failed', detail: 'crash' } })]
    expect(incomplete[0].id).not.toBe(recoverable[0].id)
    mockCommands.listIncompleteStackOperations.mockResolvedValue(ok(incomplete))
    mockCommands.listRecoverableStackOperations.mockResolvedValue(ok(recoverable))
    const store = useStacksStore()

    await store.loadRecoveries(repoPath)

    expect(store.stateFor(repoPath).incompleteOperations).toHaveLength(incomplete.length)
    expect(store.stateFor(repoPath).recoverableOperations).toHaveLength(recoverable.length)
    expect(store.stateFor(repoPath).recoverableOperations[0].state.kind).toBe('failed')
  })
})

// see NGG-468: exercise the full wire enum, including graph validation failures.
describe('stackRefusalMessage', () => {
  it('renders typed checkout outcomes without relying on the raw error message', () => {
    const error: IpcError = {
      code: 'stack',
      message: 'unstructured engine message',
      refusal: {
        kind: 'stackCheckoutRefreshFailed',
        completedPaths: ['/worktrees/first'],
        failedPath: '/worktrees/second',
        untouchedPaths: ['/worktrees/third'],
      },
    }

    const message = stackRefusalMessage(error)
    expect(message).toContain('/worktrees/first')
    expect(message).toContain('/worktrees/second')
    expect(message).toContain('/worktrees/third')
    expect(message).toContain('may have changed')
    expect(message).not.toContain(error.message)
  })

  it('renders the untracked collision refusal from its typed reason', () => {
    const error: IpcError = {
      code: 'stack',
      message: 'raw path detail',
      refusal: { kind: 'stack', reason: 'stackCheckoutRefreshUntrackedCollision' },
    }
    expect(stackRefusalMessage(error)).toBe(STACK_REFUSAL_COPY.stackCheckoutRefreshUntrackedCollision)
  })

  it('renders dedicated copy for every refusal declared by Rust', () => {
    const source = readFileSync(resolve(process.cwd(), 'crates/shared-types/src/ipc_refusal.rs'), 'utf8')
    const declared = camelCasedRustEnumVariants(source, 'IpcStackRefusal')
    expect(declared.length).toBeGreaterThan(0)
    expect(Object.keys(STACK_REFUSAL_COPY).sort()).toEqual([...declared].sort())

    for (const variant of declared) {
      const reason = variant as IpcStackRefusal
      const error: IpcError = {
        code: 'validation',
        message: 'raw engine detail',
        refusal: { kind: 'stack', reason },
      }
      const message = stackRefusalMessage(error)
      expect(message, reason).toBe(STACK_REFUSAL_COPY[reason])
      expect(message, reason).not.toBe(STACK_COPY.refusalFallback)
      expect(message, reason).not.toBe(error.message)
      expect(message.trim().length, reason).toBeGreaterThan(0)
    }
  })

  it('preserves the message of a non-stack error', () => {
    const error: IpcError = { code: 'validation', message: 'Repository input is invalid.' }
    expect(stackRefusalMessage(error)).toBe(error.message)
  })

  it('preserves another refusal family even when its reason matches a stack key', () => {
    const error: IpcError = {
      code: 'validation',
      message: 'Branch hygiene scan exceeded its branch limit.',
      refusal: { kind: 'branchHygiene', reason: 'tooManyLocalBranches' },
    }
    expect(stackRefusalMessage(error)).toBe(error.message)
  })
})
