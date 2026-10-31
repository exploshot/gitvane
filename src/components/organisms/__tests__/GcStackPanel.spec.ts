import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { shortOid } from '@/constants/oid'
import { graphData } from '@/tests/support/graphData'
import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import type { Pinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import GcStackCandidateRow from '@/components/molecules/GcStackCandidateRow.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import GcStackImportOffer from '@/components/organisms/GcStackImportOffer.vue'
import { useMessagesStore } from '@/stores/messages'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/repositoryUnavailable'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { stackJoinBranchNames, stackUpstreamMergeProbes } from '@/composables/useStackPlan'
import { STACK_GRAPH_SIDES } from '@/composables/useStackPreviewGraph'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_ANCHOR_VERDICT_LABELS,
  STACK_COPY,
  STACK_LIST_LABEL,
  STACK_JOIN_GATE_LABELS,
  STACK_IMPORT_VERIFICATION_REASON_LABELS,
  STACK_MEMBERSHIP_KEEP_OPTIONS,
  STACK_NODE_VERDICT_LABELS,
  STACK_OPERATION_STATE_LABELS,
  STACK_OPERATION_HISTORY_LIMIT,
  STACK_REFUSAL_COPY,
  STACK_RESOLUTION_PROVENANCE_EXPLAINERS,
  STACK_RESOLUTION_PROVENANCE_LABELS,
  STACK_RESOLUTION_TIER_EXPLAINERS,
  STACK_RESOLUTION_TIER_LABELS,
  STACK_RESTORE_REFUSAL_COPY,
  STACK_RESTORE_POINT_CHECKOUT_STALE,
  STACK_RESTORE_POINT_CHECKOUT_STALE_UNREFRESHABLE,
  STACK_RESTORE_POINT_REFUSAL_COPY,
  STACK_STALE_CHECKOUT_REFUSAL,
  STACK_UNDOABLE_OPERATION_STATES,
} from '@/constants/stacks'
import type { StackReparentRefusal, StackRestoreRefusal } from '@/constants/stacks'
import { STACK_COLUMN_HEADER_CLASSES, STACK_OUTCOME_LABELS, STACK_RESTORE_POINT_PREVIEW_LIMIT, STACK_ROW_COPY, STACK_VIEW_COPY } from '@/constants/stackView'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'
import { relativeShort } from '@/composables/useRelativeTime'

import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useProvidersStore } from '@/stores/providers'
import { useStacksStore } from '@/stores/stacks'
import { useToastStore } from '@/stores/toasts'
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
  NODE_B_SHA,
  partiallyMergedDetectionFixture,
  pausedStackOperationFixture,
  providerBinding,
  RESTACKED_B_SHA,
  stackBackupRestoreFixture,
  stackCheckoutRefreshFixture,
  stackEdge,
  stackImportOutcomeFixture,
  stackMergeBaseCollapseFixture,
  stackNode,
  stackNodeMergeBaseCollapseFixture,
  stackNodePreview,
  stackOperationFixture,
  stackPause,
  stackPreviewFixture,
  TRUNK_SHA,
} from '@/tests/support/stackFixtures'
import type { IpcError, ProviderAccountView, RepositoryStatus, Stack, StackBranchSummary, StackImportPreview, StackNavigationView, StackOperation, StackResolutionDetail, StackResolutionTier, StackSubmissionPreview, StackSubmissionReceipt } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  issueJobSequence: vi.fn(),
  checkoutBranch: vi.fn(),
  listBranches: vi.fn(),
  getRepositoryStatus: vi.fn(),
  getRepositoryChangeToken: vi.fn(),
  listWorktrees: vi.fn(),
  getCommitGraph: vi.fn(),
  getWorktreeOverlaps: vi.fn(),
  getStackOperation: vi.fn(),
  reconcileStack: vi.fn(),
  readStackBranchSummaries: vi.fn(),
  updateStack: vi.fn(),
  createStack: vi.fn(),
  openChangeRequestInBrowser: vi.fn(),
  listStacksForRepository: vi.fn(),
  adoptStackCandidate: vi.fn(),
  stackRevision: vi.fn(),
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
  getStackNavigationView: vi.fn(),
  getStackProviderProjection: vi.fn(),
  detectStackMerge: vi.fn(),
  reparentStackOntoMergedUpstream: vi.fn(),
  resetBranch: vi.fn(),
  pushBranch: vi.fn(),
  previewStackSubmission: vi.fn(),
  confirmStackSubmission: vi.fn(),
  recoverUncertainStackSubmission: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers() })

const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const listing = (stacks: unknown[]) => ok({ stacks, candidates: [], rejected: [], discoveryState: 'available' })
const RAW_IPC_MESSAGE = 'restack preview generation 41 is stale'
const REPARENT_REFUSAL_PREFIX = 'reparent'
const staleRefusal = () => ({
  status: 'error' as const,
  error: {
    code: 'stack' as const,
    message: RAW_IPC_MESSAGE,
    refusal: { kind: 'stack' as const, reason: 'restackPreviewStale' as const },
  } as IpcError,
})

function isStackRestoreRefusal(value: string): value is StackRestoreRefusal {
  return value in STACK_RESTORE_REFUSAL_COPY
}

function restoreRefusalReasons(): StackRestoreRefusal[] {
  return Object.keys(STACK_RESTORE_REFUSAL_COPY).filter(isStackRestoreRefusal)
}

function restoreRefusal(reason: StackRestoreRefusal): { status: 'error'; error: IpcError } {
  return {
    status: 'error',
    error: {
      code: 'stack',
      message: RAW_IPC_MESSAGE,
      refusal: { kind: 'stack', reason },
    },
  }
}

function staleCheckoutRefusal(): { status: 'error'; error: IpcError } {
  return {
    status: 'error',
    error: {
      code: 'stack',
      message: RAW_IPC_MESSAGE,
      refusal: { kind: 'stack', reason: STACK_STALE_CHECKOUT_REFUSAL },
    },
  }
}

function isStackReparentRefusal(value: string): value is StackReparentRefusal {
  return value.startsWith(REPARENT_REFUSAL_PREFIX) && value in STACK_REFUSAL_COPY
}

function reparentRefusalReasons(): StackReparentRefusal[] {
  return Object.keys(STACK_REFUSAL_COPY).filter(isStackReparentRefusal)
}

function reparentRefusal(reason: StackReparentRefusal): { status: 'error'; error: IpcError } {
  return {
    status: 'error',
    error: {
      code: 'stack',
      message: RAW_IPC_MESSAGE,
      refusal: { kind: 'stack', reason },
    },
  }
}

const repoPath = '/qa/gitvane'
const RESTORE_TEST_BRANCH_COUNT = 14
const RESTORE_TEST_AGE_SECONDS = 300
const RESTORE_INVALID_TIMESTAMP = 1e25
const EXPECTED_RESTORE_REFUSAL_COUNT = 7
const FOREIGN_OPERATION_ID = '00000000-0000-4000-8000-0000000000ff'
const ALREADY_APPLIED_OPERATION_ID = '00000000-0000-4000-8000-0000000000fe'
const EXPECTED_REPARENT_REFUSAL_COUNT = 9
const DELETED_PARENT_BRANCH = 'feature/a'
const REPARENTED_CHILD_BRANCH = 'feature/b'
const TRUNK_BRANCH = 'main'
const FAILURE_DETAIL = 'the restack engine stopped on feature/c'
const MOVED_UNDO_BRANCHES = ['feature/b', 'feature/c']
const STALE_CHECKOUT_BRANCHES = ['feature/c']
const EXPECTED_STALE_CHECKOUT_COUNT = 1
const UNMOVED_UNDO_BRANCHES = ['feature/a']

const ipcFailure = () => ({ status: 'error' as const, error: { code: 'ipc' as const, message: RAW_IPC_MESSAGE } })

type StackOperationStateKind = StackOperation['state']['kind']

function isOperationStateKind(value: string): value is StackOperationStateKind {
  return value in STACK_OPERATION_STATE_LABELS
}

function operationState(kind: StackOperationStateKind): StackOperation['state'] {
  switch (kind) {
    case 'planned': return { kind: 'planned' }
    case 'running': return { kind: 'running' }
    case 'paused': return { kind: 'paused', pauses: [stackPause('feature/c')] }
    case 'completed': return { kind: 'completed' }
    case 'aborted': return { kind: 'aborted' }
    case 'failed': return { kind: 'failed', detail: FAILURE_DETAIL }
  }
}

function movedRefCount(restore: { restoredRefs: readonly { restoredOid: string; revertedOid: string }[] }): number {
  return restore.restoredRefs.filter((entry) => entry.restoredOid !== entry.revertedOid).length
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
  mockCommands.confirmStackSubmission,
]

function mutatingCalls(): number {
  return MUTATING_COMMANDS.reduce((total, command) => total + command.mock.calls.length, 0)
}

const JOIN_SECONDARY_PARENT = 'feature/c'
const JOIN_POSITION_INDEX = 3
const JOIN_POSITION_COUNT = 5

function navigationView(branchName: string, gateOpen: boolean | null): StackNavigationView {
  return {
    stackId: diamondStackFixture().id,
    branchName,
    position: { index: JOIN_POSITION_INDEX, count: JOIN_POSITION_COUNT },
    parents: [],
    children: [],
    join: gateOpen === null
      ? null
      : { secondaryParents: [{ branchName: JOIN_SECONDARY_PARENT, changeRequestNumber: null }], gateOpen },
  }
}

function submissionPreviewFixture(stack: Stack): StackSubmissionPreview {
  const stackId = stack.id
  const binding = providerBinding(17, 'main')
  const layer = { branchName: 'feature/a', tipOid: NODE_A_SHA, providerBinding: binding }
  return {
    repositoryIdentity: 'repo', stackId, stackSchemaVersion: 1, trunkBranch: 'main', remoteName: 'origin',
    rootBranch: null,
    layersBottomToTop: [layer],
    observedRemoteTips: stack.nodes.map((node) => ({
      branchName: node.branchName,
      tip: { kind: 'atOid', oid: node.branchName === layer.branchName ? NODE_B_SHA : node.tipOid },
    })),
    providerSyncSteps: [],
    plannedActions: [
      { kind: 'leasePush', layer, leaseFence: { kind: 'atOid', oid: NODE_B_SHA } },
      { kind: 'retargetBase', branchName: layer.branchName, binding, projectedBase: { branchName: layer.branchName, targetBranch: 'main' } },
    ],
    providerProjection: { stackId, nativeChains: [], nativeChildByBranch: {}, baseChains: [], changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [] },
  }
}

function submissionReceiptFixture(): StackSubmissionReceipt {
  return { operationId: 'submission-1', outcome: { kind: 'completed' } }
}

it('recovers an uncertain submission by operation ID and displays the recorded outcome', async () => {
  const stack = diamondStackFixture()
  const layer = { branchName: 'feature/a', tipOid: NODE_A_SHA, providerBinding: null }
  const uncertain = stackOperationFixture({
    id: 'submission-recovery', stackId: stack.id, kind: 'submit', state: { kind: 'failed', detail: 'uncertain' },
    steps: [{ ordinal: 0, branchName: layer.branchName, action: { kind: 'leasePush', remoteName: 'origin', layer, leaseFence: { kind: 'absent' } }, state: 'uncertain', resolution: null }],
  })
  const recovered = { ...uncertain, steps: uncertain.steps.map((step) => ({ ...step, state: 'notApplied' as const })) }
  mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
  mockCommands.listRecoverableStackOperations.mockResolvedValueOnce(ok([uncertain])).mockResolvedValue(ok([recovered]))
  mockCommands.recoverUncertainStackSubmission.mockResolvedValue(ok(recovered))

  const { wrapper, store } = panel(liveTips([stack]))
  await flushPromises()
  const button = wrapper.get('[data-stack-recover="submission-recovery"]')
  await button.trigger('click')
  await flushPromises()

  expect(mockCommands.recoverUncertainStackSubmission).toHaveBeenCalledWith(repoPath, uncertain.id)
  expect(store.stateFor(repoPath).operationsByStack[stack.id]?.find((entry) => entry.id === uncertain.id)?.steps[0]?.state).toBe('notApplied')
  expect(wrapper.find('[data-stack-recover="submission-recovery"]').exists()).toBe(false)
  expect(wrapper.text()).toContain('Not applied')
})

it('shows rejected local candidates alongside a valid saved stack', async () => {
  const stack = diamondStackFixture()
  mockCommands.listStacksForRepository.mockResolvedValue(ok({
    stacks: [stack],
    candidates: [],
    rejected: [{ branchNames: ['huge/a'], reason: 'stack exceeds the node limit' }],
    discoveryState: 'available',
  }))

  const { wrapper } = panel(liveTips([stack]))
  await flushPromises()

  expect(wrapper.find('[data-stack-discovery-rejected]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.identity.kind === 'stack-discovery'
    && item.text === 'stack exceeds the node limit' && item.detail === 'huge/a')).toBe(true)
  expect(wrapper.get('[data-stack-trunk]').text()).toContain(stack.trunkBranch)
})

it('shows typed repository discovery unavailability while keeping saved stacks visible', async () => {
  const stack = diamondStackFixture()
  mockCommands.stackRevision.mockResolvedValue({
    status: 'error', error: { code: 'repository_not_found', message: 'Repository unavailable' },
  })
  mockCommands.listStacksForRepository.mockResolvedValue(ok({
    stacks: [stack], candidates: [], rejected: [], discoveryState: 'repositoryUnavailable',
  }))

  const { wrapper } = panel(liveTips([stack]))
  await flushPromises()

  expect(useMessagesStore().items.some(item => item.text === STACK_COPY.discoveryRepositoryUnavailable)).toBe(true)
  expect(wrapper.find(`[data-stack-id="${stack.id}"]`).exists()).toBe(true)
  expect(mockCommands.stackRevision).not.toHaveBeenCalled()
  expect(wrapper.find('[data-stack-load-error]').exists()).toBe(false)
})

it('clears checked live stack data when discovery loses the repository and a stack is removed', async () => {
  const removed = diamondStackFixture()
  const retained = linearStackFixture()
  mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([removed, retained]))
    .mockResolvedValueOnce(ok({
      stacks: [retained], candidates: [], rejected: [], discoveryState: 'repositoryUnavailable',
    }))
  const { wrapper, store } = panel(liveTips([removed, retained]))
  await flushPromises()
  expect(store.stateFor(repoPath).reconciliationByStack[removed.id]).toHaveLength(removed.nodes.length)

  store.selectStack(repoPath, retained.id)
  await store.reconcile(repoPath, retained)
  await flushPromises()
  expect(wrapper.get('[data-stack-summary]').text()).toContain(STACK_ROW_COPY.inSyncCount(retained.nodes.length))

  await store.reload(repoPath)
  await flushPromises()

  const state = store.stateFor(repoPath)
  expect(state.discoveryState).toBe('repositoryUnavailable')
  expect(state.reconciliationByStack).toEqual({})
  expect(state.reconciliationPending).toEqual({})
  expect(state.reconciliationErrors).toEqual({})
  expect(state.branchSummaries).toEqual([])
  expect(state.lastRefreshedAt).toBeNull()
  expect(useMessagesStore().items.some(item => item.text === STACK_COPY.discoveryRepositoryUnavailable)).toBe(true)
  expect(wrapper.find('[data-stack-summary]').exists()).toBe(false)
  expect(wrapper.find('[data-stack-empty]').exists()).toBe(false)
  expect(wrapper.find('[data-stack-id]').exists()).toBe(true)
})

it('shows a candidate and adopts it through the stack store', async () => {
  const stack = diamondStackFixture()
  mockCommands.listStacksForRepository.mockResolvedValueOnce(ok({
    stacks: [], candidates: [{ stack, overlappingStackIds: [] }], rejected: [], discoveryState: 'available',
  })).mockResolvedValueOnce(listing([stack]))
  mockCommands.adoptStackCandidate.mockResolvedValue(ok(stack))
  const { wrapper } = panel(liveTips([stack]))
  await flushPromises()

  expect(wrapper.find('[data-stack-candidates]').exists()).toBe(true)
  const emptyStates = wrapper.findAll('[data-stack-empty]')
  expect(emptyStates.length).toBeGreaterThan(0)
  expect(emptyStates).toHaveLength(1)
  expect(emptyStates[0]?.text()).toContain(STACK_VIEW_COPY.candidatesReason)
  const actions = wrapper.get('[data-stack-empty]').findAllComponents(GcButton)
  expect(actions.length).toBeGreaterThan(0)
  expect(actions).toHaveLength(2)
  const band = wrapper.get('[data-stack-candidates]')
  expect(band.classes()).toEqual(expect.arrayContaining(['min-w-0', 'border-b', 'border-bd']))
  expect(band.findComponent(GcSectionHeader).classes()).toEqual(expect.arrayContaining(STACK_COLUMN_HEADER_CLASSES.split(' ')))
  const row = band.getComponent(GcStackCandidateRow)
  expect(row.findAllComponents(GcBranchChip).map((chip) => chip.props('name')))
    .toEqual([stack.trunkBranch, ...stack.nodes.map((node) => node.branchName)])
  expect(row.findAllComponents(GcIcon).filter((icon) => icon.props('name') === 'chevronRight'))
    .toHaveLength(stack.nodes.length)
  expect(row.element.getAttribute('role')).toBe('group')
  expect(row.get('.whitespace-nowrap').classes()).toContain('overflow-x-auto')
  expect(row.getComponent(GcButton).props()).toMatchObject({ size: 'sm', variant: 'secondary' })
  await wrapper.get(`[data-stack-adopt-candidate="${stack.id}"]`).trigger('click')
  await flushPromises()
  expect(mockCommands.adoptStackCandidate).toHaveBeenCalledWith(repoPath, stack.id, null)
  expect(wrapper.find('[data-stack-candidates]').exists()).toBe(false)
})

it('names a saved stack overlap and adopts the candidate into it', async () => {
  const saved = diamondStackFixture({ id: 'saved-stack' })
  const candidate = diamondStackFixture({ id: 'discovered-stack' })
  mockCommands.listStacksForRepository.mockResolvedValueOnce(ok({
    stacks: [saved], candidates: [{ stack: candidate, overlappingStackIds: [saved.id] }], rejected: [], discoveryState: 'available',
  })).mockResolvedValueOnce(listing([saved]))
  mockCommands.adoptStackCandidate.mockResolvedValue(ok(saved))
  const { wrapper } = panel(liveTips([saved]))
  await flushPromises()

  expect(wrapper.get(`[data-stack-candidate="${candidate.id}"]`).text()).toContain(saved.id)
  expect(wrapper.get(`[data-stack-candidate="${candidate.id}"] .text-gc-11.text-tx3`).text())
    .toContain(STACK_COPY.discoveryOverlap(saved.id))
  await wrapper.get(`[data-stack-adopt-candidate="${candidate.id}"]`).trigger('click')
  await flushPromises()
  expect(mockCommands.adoptStackCandidate).toHaveBeenCalledWith(repoPath, candidate.id, saved.id)
})

  it('shows only the typed load error when the repository becomes unavailable', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue({
      status: 'error', error: { code: 'ipc', message: 'repository unavailable' },
    })
    const { wrapper, messages } = panel()
    const messageCount = messages.items.length
    await flushPromises()

    const failureEntry = messages.items.at(-1)
    expect(messages.items).toHaveLength(messageCount + 1)
    expect(failureEntry?.severity).toBe('error')
    expect(failureEntry?.text).toContain('repository unavailable')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('repository unavailable')
    expect(wrapper.text()).not.toContain(failureEntry?.text)
  expect(wrapper.find('[data-stack-empty]').exists()).toBe(false)
  expect(wrapper.find('[data-stack-candidates]').exists()).toBe(false)
})

it('waits for a repository lease holder before recovering submission', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  try {
    const stack = diamondStackFixture()
    const layer = { branchName: 'feature/a', tipOid: NODE_A_SHA, providerBinding: null }
    const uncertain = stackOperationFixture({
      id: 'submission-recovery-lease-held', stackId: stack.id, kind: 'submit',
      state: { kind: 'failed', detail: 'uncertain' },
      steps: [{ ordinal: 0, branchName: layer.branchName,
        action: { kind: 'leasePush', remoteName: 'origin', layer, leaseFence: { kind: 'absent' } },
        state: 'uncertain', resolution: null }],
    })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.listRecoverableStackOperations.mockResolvedValue(ok([uncertain]))
    mockCommands.recoverUncertainStackSubmission.mockResolvedValueOnce({
      status: 'error', error: { code: 'worktree_occupied_by_agent', message: 'worktree /private/path owned by agent agent-private for task task-private' },
    }).mockResolvedValue(ok(uncertain))

    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()
    await wrapper.get(`[data-stack-recover="${uncertain.id}"]`).trigger('click')
    await flushPromises()

    expect(mockCommands.recoverUncertainStackSubmission).toHaveBeenCalledOnce()
    expect(useMessagesStore().items.filter(item => item.failure?.code === TRANSIENT_ERROR_CODE.providerLeaseBusy)).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()
    expect(mockCommands.recoverUncertainStackSubmission).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).not.toContain('agent-private')
    expect(wrapper.text()).not.toContain('task-private')
    expect(wrapper.text()).not.toContain('worktree /private/path owned by agent agent-private for task task-private')
    expect(wrapper.find('[data-stack-operation-error]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-recover-error]').exists()).toBe(false)
  } finally { vi.useRealTimers() }
})

let jobSequence = 0
beforeEach(() => {
  Object.values(mockCommands).forEach((command) => { command.mockReset() })
  jobSequence = 0
  mockCommands.issueJobSequence.mockImplementation(async () => ok(++jobSequence))
  mockCommands.listBranches.mockImplementation(async () => ok([...liveTips()].map(([name, targetSha]) => makeBranch(name, targetSha))))
  mockCommands.getRepositoryStatus.mockResolvedValue(ok({ head: 'main', headSha: TRUNK_SHA, detached: false, entries: [] } satisfies RepositoryStatus))
  mockCommands.getRepositoryChangeToken.mockResolvedValue(ok(TRUNK_SHA))
  mockCommands.listWorktrees.mockResolvedValue(ok([]))
  mockCommands.getCommitGraph.mockResolvedValue(ok(graphData([])))
  mockCommands.getWorktreeOverlaps.mockResolvedValue(ok({ generation: 'overlap-generation', overlaps: [], unavailable: [], truncated: [] }))
  mockCommands.stackRevision.mockResolvedValue(ok(0))
  mockCommands.getStackOperation.mockImplementation(async (_repoPath: string, operationId: string) =>
    ok(stackOperationFixture({ id: operationId })),
  )
  mockCommands.reconcileStack.mockImplementation(async (_repoPath: string, stack: Stack) =>
    ok(stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'inSync' } }))),
  )
  mockCommands.readStackBranchSummaries.mockImplementation(async (_repoPath: string, stack: Stack) =>
    ok(stack.nodes.map((node) => ({
      branchName: node.branchName,
      parentBranch: stack.edges.find((edge) => edge.primary && edge.childBranch === node.branchName)?.parentBranch ?? stack.trunkBranch,
      parentTipOid: TRUNK_SHA,
      baseOid: TRUNK_SHA,
      tipOid: node.tipOid,
      ahead: 1, behind: 0, filesChanged: 1, additions: 3, deletions: 1,
      commits: [{ oid: node.tipOid, subject: 'Branch commit' }], commitsTruncated: false,
      checkedOut: false, canAdoptTip: false, pullRequest: null, unavailable: null,
    } satisfies StackBranchSummary))),
  )
  mockCommands.updateStack.mockImplementation(async (_repoPath: string, stack: Stack) => ok(stack))
  mockCommands.listIncompleteStackOperations.mockResolvedValue(ok([]))
  mockCommands.listRecoverableStackOperations.mockResolvedValue(ok([]))
  mockCommands.listStackRestorePoints.mockResolvedValue(ok([]))
  mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'notMerged' }))
  mockCommands.previewStackImport.mockResolvedValue(ok(null))
  mockCommands.getStackNavigationView.mockResolvedValue(ok(navigationView(JOIN_SECONDARY_PARENT, null)))
})

function liveTips(stacks: readonly Stack[] = [], overrides: Readonly<Record<string, string>> = {}): ReadonlyMap<string, string> {
  const recorded = Object.fromEntries(stacks.flatMap((stack) => stack.nodes.map((node) => [node.branchName, node.tipOid])))
  return branchTipsFixture({ ...recorded, ...overrides })
}

function deletedParentStack(): Stack {
  return diamondStackFixture({
    nodes: [stackNode(DELETED_PARENT_BRANCH, NODE_A_SHA), stackNode(REPARENTED_CHILD_BRANCH, NODE_B_SHA)],
    edges: [
      stackEdge(DELETED_PARENT_BRANCH, TRUNK_BRANCH, TRUNK_SHA),
      stackEdge(REPARENTED_CHILD_BRANCH, DELETED_PARENT_BRANCH, NODE_A_SHA),
    ],
  })
}

function deletedParentTips(stack: Stack): ReadonlyMap<string, string> {
  return new Map([...liveTips([stack])].filter(([branchName]) => branchName !== DELETED_PARENT_BRANCH))
}

function seedBranches(pinia: Pinia, tips: ReadonlyMap<string, string>): void {
  useRepositoryStore(pinia).$patch({ repoPath, loadState: 'ready', branchesLoaded: true, branches: [...tips].map(([name, targetSha]) => makeBranch(name, targetSha)) })
}

function panel(tips: ReadonlyMap<string, string> = liveTips()) {
  const pinia = createPinia()
  seedBranches(pinia, tips)
  const stacks = useStacksStore(pinia)
  mockCommands.getStackProviderProjection.mockImplementation(async (_repoPath: string, stack: Stack) => ok({
    stackId: stack.id, nativeChildByBranch: {}, nativeChains: [], baseChains: [],
    changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
  }))
  vi.spyOn(stacks, 'getStackProviderProjection')
  const wrapper = mount(GcStackPanel, {
    props: { repoPath },
    global: { plugins: [pinia], stubs: { GcConflictResolutionPanel: true, Teleport: true } },
  })
  return { wrapper, store: stacks, messages: useMessagesStore(pinia), tasks: useBackgroundTasksStore(pinia), toasts: useToastStore(pinia), providers: useProvidersStore(pinia), repository: useRepositoryStore(pinia) }
}

function stackRows(wrapper: ReturnType<typeof panel>['wrapper']) {
  return wrapper.findAllComponents(GcStackNodeRow).filter((row) => row.props('trailingOid') === undefined && !row.props('historical'))
}

function stackHistoryRows(wrapper: ReturnType<typeof panel>['wrapper']) {
  const history = wrapper.get('[data-stack-operation-history]')
  return wrapper.findAllComponents(GcStackNodeRow).filter((row) => history.element.contains(row.element))
}

async function appliedRestack(operation: StackOperation = stackOperationFixture()) {
  const stack = diamondStackFixture()
  mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
  mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
  mockCommands.applyStackRestack.mockResolvedValue(ok(operation))

  const mounted = panel()
  await flushPromises()
  await mounted.wrapper.get('[data-stack-build-preview]').trigger('click')
  await flushPromises()
  await mounted.wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
  await vi.waitFor(() => {
    expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(1)
    expect(mounted.wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(false)
    expect(mounted.store.stateFor(repoPath).applyBusy).toBe(false)
  })
  return { ...mounted, operation }
}

async function importPreviewPanel(preview: StackImportPreview) {
  mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
  mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: string) =>
    ok(tool === GRAPHITE_TOOL ? preview : null),
  )
  const mounted = panel()
  await vi.waitFor(() => {
    expect(mounted.store.stateFor(repoPath).importDetection.kind).toBe('importable')
    expect(mounted.store.stateFor(repoPath).importDetectionBusy).toBe(false)
  })
  await flushPromises()
  await mounted.wrapper.get('[data-stack-open-import-preview]').trigger('click')
  await flushPromises()
  expect(mounted.wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(true)
  return mounted
}

describe('GcStackPanel', () => {
  it('keeps stack loading progress in Background jobs', async () => {
    let completeLoad: ((value: ReturnType<typeof listing>) => void) | undefined
    mockCommands.listStacksForRepository.mockImplementationOnce(() => new Promise(resolve => { completeLoad = resolve }))
    const { wrapper, store, tasks } = panel()
    await flushPromises()

    expect(wrapper.find('.sp-rail').exists()).toBe(true)
    expect(wrapper.find('.sp-main').exists()).toBe(true)
    expect(wrapper.findAll('[data-ui="skeleton"]')).toHaveLength(0)
    expect(wrapper.find('[data-stack-list-loading]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-loading]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-empty]').exists()).toBe(false)
    expect(tasks.tasks.filter(task => task.subject === STACK_COPY.loading).length).toBeGreaterThan(0)
    expect(store.stateFor(repoPath).loadState).toBe('loading')

    expect(completeLoad).toBeTypeOf('function')
    completeLoad?.(listing([]))
    await flushPromises()
  })

  it('NGG-1940 explains an empty repository and offers create and import actions', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper } = panel()
    await flushPromises()

    const emptyStates = wrapper.findAllComponents(GcEmptyState)
    expect(emptyStates.length).toBeGreaterThan(0)
    expect(emptyStates.filter(empty => empty.attributes('data-stack-empty') !== undefined)).toHaveLength(1)
    expect(emptyStates.find(empty => empty.attributes('data-stack-empty') !== undefined)?.props('appearance')).toBe('stackTrunk')
    expect(wrapper.get('[data-stack-empty]').text()).toContain(STACK_VIEW_COPY.noStacksReason)
    expect(wrapper.get('.sp-main-content').findAllComponents(GcSectionHeader).filter((header: VueWrapper<InstanceType<typeof GcSectionHeader>>) => header.props('title') === STACK_VIEW_COPY.stackOverview)).toHaveLength(1)
    const actions = wrapper.get('[data-stack-empty]').findAllComponents(GcButton)
    expect(actions.length).toBeGreaterThan(0)
    expect(actions).toHaveLength(2)
    expect(actions.map((action: VueWrapper) => action.text())).toEqual([STACK_VIEW_COPY.createStack, STACK_VIEW_COPY.importStack])
    expect(wrapper.find('.sp-inspector').exists()).toBe(false)
    expect(wrapper.find('.sp-restores-aside').exists()).toBe(true)
    expect(wrapper.find('[data-stack-timeline]').exists()).toBe(true)
    expect(wrapper.get('.sp-shell').classes()).not.toContain('sp-shell--with-inspector')
    await wrapper.get('[data-stack-create]').trigger('click')
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(true)
  })

  it('NGG-1985 keeps one empty state and one import entry point in the main pane', async () => {
    const preview = graphiteImportPreviewFixture()
    expect(preview.stacks.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: string) =>
      ok(tool === GRAPHITE_TOOL ? preview : null))
    const { wrapper, store } = panel()
    await vi.waitFor(() => expect(store.stateFor(repoPath).importDetection.kind).toBe('importable'))
    await flushPromises()

    expect(wrapper.findAll('[data-stack-empty]')).toHaveLength(1)
    expect(wrapper.findAllComponents(GcEmptyState).find(empty => empty.attributes('data-stack-empty') !== undefined)?.props('appearance')).toBe('stackTrunk')
    expect(wrapper.get('[data-stack-empty]').get('h2').text()).toBe(STACK_VIEW_COPY.trunkOnlyHeading)
    expect(wrapper.get('.sp-main-content').findAllComponents(GcSectionHeader).filter((header: VueWrapper<InstanceType<typeof GcSectionHeader>>) => header.props('title') === STACK_VIEW_COPY.stackOverview)).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-list-empty]')).toHaveLength(0)
    expect(wrapper.findAll('[data-ui="stacks.import-offer"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-open-import-preview]')).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-import]')).toHaveLength(0)
    expect(wrapper.get('[data-stack-empty]').find('[data-ui="stacks.import-offer"]').exists()).toBe(true)
    expect(wrapper.get('.sp-rail').find('[data-ui="stacks.import-offer"]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-empty]').text()).not.toMatch(/\b(?:above|below)\b/i)
    const actions = wrapper.get('[data-stack-empty]').findAllComponents(GcButton)
    expect(actions.find((action: VueWrapper<InstanceType<typeof GcButton>>) => action.attributes('data-stack-create') !== undefined)?.props('variant')).toBe('secondary')
    expect(actions.find((action: VueWrapper<InstanceType<typeof GcButton>>) => action.attributes('data-stack-open-import-preview') !== undefined)?.props('variant')).toBe('primary')
    expect(wrapper.find('.sp-restores-aside').exists()).toBe(true)
  })

  it('NGG-1940 explains unavailable discovery without saved stacks and offers actions', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(ok({
      stacks: [], candidates: [], rejected: [], discoveryState: 'repositoryUnavailable',
    }))
    const { wrapper } = panel()
    await flushPromises()

    const emptyStates = wrapper.findAll('[data-stack-empty]')
    expect(emptyStates.length).toBeGreaterThan(0)
    expect(emptyStates).toHaveLength(1)
    expect(emptyStates[0]?.text()).toContain(STACK_VIEW_COPY.repositoryUnavailable)
    const actions = wrapper.get('[data-stack-empty]').findAllComponents(GcButton)
    expect(actions.length).toBeGreaterThan(0)
    expect(actions).toHaveLength(2)
    expect(actions.map((action: VueWrapper) => action.text())).toEqual([STACK_VIEW_COPY.createStack, STACK_VIEW_COPY.importStack])
  })

  it('NGG-1940 publishes unsupported import format and does not show an inline error', async () => {
    const formatFailure = 'Graphite metadata version is unsupported'
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: string) => tool === GRAPHITE_TOOL
      ? { status: 'error', error: { code: 'stack', message: formatFailure,
        refusal: { kind: 'stack', reason: 'foreignSchemaUnsupported' } } }
      : ok(null))
    const { wrapper, store, messages, toasts } = panel()
    await vi.waitFor(() => expect(messages.items.filter(item =>
      item.text === STACK_COPY.importUnsupportedVersion(FOREIGN_STACK_TOOL_LABELS[GRAPHITE_TOOL]))).toHaveLength(1))
    await flushPromises()
    expect(store.stateFor(repoPath).importDetection.kind).toBe('none')

    const failures = messages.items.filter(item => item.text === STACK_COPY.importUnsupportedVersion(FOREIGN_STACK_TOOL_LABELS[GRAPHITE_TOOL]))
    expect(messages.items.length).toBeGreaterThan(0)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.severity).toBe('error')
    expect(failures[0]?.detail).toBe(formatFailure)
    expect(toasts.items.length).toBeGreaterThan(0)
    expect(toasts.items.some(item => item.kind === 'error' && item.message === failures[0]?.text)).toBe(true)
    expect(wrapper.find('[data-ui="stacks.import-unsupported"]').exists()).toBe(false)
  })

  it('NGG-1940 sends stack load errors to the message centre without inline errors', async () => {
    const failure = 'stack listing failed'
    mockCommands.listStacksForRepository.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: failure } })
    const { wrapper, messages } = panel()
    await flushPromises()

    const failures = messages.items.filter(item => item.text === failure)
    expect(failures.length).toBeGreaterThan(0)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.severity).toBe('error')
    expect(wrapper.find('[data-stack-load-error]').exists()).toBe(false)
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(failure)
    expect(wrapper.find('[data-stack-empty]').exists()).toBe(false)
  })

  it('NGG-1940 selects the first stack and shows its detail pane', async () => {
    const first = linearStackFixture({ id: 'first-stack' })
    const second = diamondStackFixture({ id: 'second-stack' })
    const candidates = [first, second]
    mockCommands.listStacksForRepository.mockResolvedValue(listing(candidates))
    const { wrapper, store } = panel(liveTips(candidates))
    await flushPromises()

    const rows = wrapper.findAll('[data-stack-id]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(candidates.length)
    expect(store.stateFor(repoPath).selectedStackId).toBe(first.id)
    expect(wrapper.get(`[data-stack-id="${first.id}"]`).attributes('aria-pressed')).toBe('true')
    expect(wrapper.get('.sp-shell').classes()).toContain('sp-shell--with-inspector')
    expect(wrapper.find('.sp-inspector').exists()).toBe(true)
  })

  it('keeps native titles off mounted stack row and selected detail OID ancestors', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const row = wrapper.get('[data-stack-row-details="feature/a"]')
    const detail = wrapper.get('[data-stack-selected-detail] dl')
    expect(row.findAllComponents(GcOidToken)).toHaveLength(1)
    expect(detail.findAllComponents(GcOidToken)).toHaveLength(2)
    expect(row.findAll('[title]')).toHaveLength(0)
    expect(detail.findAll('[title]')).toHaveLength(0)
  })

  it('NGG-1721 uses shared islands, segmented modes, status chips and button hierarchy across stack surfaces', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(stackPreviewFixture(stack.id, [stackNodePreview('feature/a', 'unchanged')])))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const cards = wrapper.get('[data-ui="stacks.list"]').findAllComponents(GcSurface)
    expect(cards.length).toBeGreaterThan(0)
    expect(cards).toHaveLength(1)
    const islands = wrapper.findAllComponents(GcSurface)
    expect(islands.length).toBeGreaterThan(0)
    for (const surface of ['sp-rail', 'sp-main', 'sp-inspector']) {
      expect(islands.some((island) => island.classes().includes(surface))).toBe(true)
    }
    for (const surface of ['sp-title', 'sp-lanes', 'sp-detail']) {
      expect(islands.some((island) => island.classes().includes(surface))).toBe(true)
    }
    expect(islands.some((island) => island.attributes('data-stack-timeline') !== undefined)).toBe(true)
    expect(islands.some((island) => island.attributes('data-stack-restore-points') !== undefined)).toBe(true)
    expect(wrapper.get('.sp-rail').findComponent(GcSectionHeader).props('title')).toBe(STACK_VIEW_COPY.stacks)
    expect(wrapper.get('.sp-main').findComponent(GcSectionHeader).props('title')).toBe(STACK_VIEW_COPY.stackOverview)
    expect(wrapper.get('[data-stack-timeline]').findComponent(GcSectionHeader).props('title')).toBe(STACK_VIEW_COPY.timeline)
    expect([
      wrapper.get('.sp-rail').findComponent(GcSectionHeader).props('variant'),
      wrapper.get('.sp-main').findComponent(GcSectionHeader).props('variant'),
      wrapper.get('[data-stack-timeline]').findComponent(GcSectionHeader).props('variant'),
    ]).toEqual(['eyebrow', 'eyebrow', 'eyebrow'])
    const modes = wrapper.get('.sp-mode-row').findAll('button')
    const chips = wrapper.get('[data-stack-summary]').findAllComponents(GcStatusPill)
    const buttons = wrapper.findAllComponents(GcButton)
    expect(modes.length).toBeGreaterThan(0)
    expect(modes).toHaveLength(3)
    expect(modes.map(mode => mode.text())).toEqual([STACK_VIEW_COPY.native, STACK_VIEW_COPY.tree, STACK_VIEW_COPY.overview])
    expect(chips.length).toBeGreaterThan(0)
    expect(chips).toHaveLength(3)
    expect(buttons.length).toBeGreaterThan(0)
    const primary = buttons.find((button) => button.attributes('data-stack-build-preview') !== undefined)
    const secondary = buttons.find((button) => button.attributes('data-stack-submission-preview-open') !== undefined)
    const tertiary = buttons.find((button) => button.attributes('data-stack-check-merges') !== undefined)
    expect(primary?.props('variant')).toBe('primary')
    expect(secondary?.props('variant')).toBe('secondary')
    expect(tertiary?.props('variant')).toBe('ghost')
    expect(wrapper.get('[data-stack-summary]').get('time').text()).not.toMatch(/\b(?:AM|PM)\b/)
    expect(wrapper.get('.sp-lanes').findAll('[role="columnheader"]').length).toBeGreaterThan(0)
    expect(wrapper.get('.sp-lanes [role="columnheader"]:first-child').text()).not.toBe('#')
    expect(wrapper.find('.sp-lanes .stack-lane-graph__legend').exists()).toBe(false)
    const segments = wrapper.findComponent(GcTabs).findAll('[role="tab"]')
    expect(segments.length).toBeGreaterThan(0)
    await segments[0]!.trigger('click')
    expect(segments[0]!.attributes('aria-selected')).toBe('true')
    expect(wrapper.get('.sp-lanes').attributes('data-stack-mode')).toBe('native')
    expect(wrapper.getComponent(GcStackLaneGraph).props('compact')).toBe(true)
    expect(wrapper.find('.sp-lanes [role="columnheader"]').exists()).toBe(false)
    await segments[1]!.trigger('click')
    await flushPromises()
    expect(segments[1]!.attributes('aria-selected')).toBe('true')
    expect(wrapper.get('.sp-lanes').attributes('data-stack-mode')).toBe('tree')
    expect(wrapper.getComponent(GcStackLaneGraph).props('compact')).toBe(false)
    expect(wrapper.getComponent(GcStackLaneGraph).props('overview')).toBe(true)
    expect(wrapper.get('.sp-lanes').findAll('[role="columnheader"]')).toHaveLength(7)
    await segments[2]!.trigger('click')
    expect(wrapper.get('.sp-lanes').attributes('data-stack-mode')).toBe('overview')
    expect(wrapper.getComponent(GcStackLaneGraph).props('overview')).toBe(false)
    expect(wrapper.getComponent(GcStackLaneGraph).props('showStep')).toBe(false)
    expect(wrapper.get('.sp-lanes').findAll('[role="columnheader"]').map((header) => header.text())).not.toContain('#')
    expect(mockCommands.previewStackRestack).not.toHaveBeenCalled()
  })

  it('NGG-1721 matches the populated stack list, overview and action hierarchy', async () => {
    const stack = diamondStackFixture({ displayName: 'Phase 4 delivery' })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.reconcileStack.mockImplementation(async () => ok(stack.nodes.map((node, index) => ({
      branchName: node.branchName,
      outcome: index === 0 ? { kind: 'parentMoved', movedParents: ['main'] } : { kind: 'inSync' },
    }))))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const cards = wrapper.get('[data-ui="stacks.list"]').findAllComponents(GcSurface)
    expect(cards.length).toBeGreaterThan(0)
    expect(cards).toHaveLength(1)
    expect(cards[0]!.classes()).toContain('is-selected')
    expect(cards[0]!.text()).toContain(STACK_VIEW_COPY.trunkCard(stack.trunkBranch))
    expect(cards[0]!.text()).toContain(STACK_VIEW_COPY.tree)
    expect(cards[0]!.text()).toContain(STACK_COPY.nodeCount(stack.nodes.length))
    expect(cards[0]!.find('.sp-health-dot').attributes('aria-label')).toBe(STACK_VIEW_COPY.needsAttention)
    expect(wrapper.get('.sp-list-footer').text()).toBe(STACK_VIEW_COPY.stackListFooter)
    expect(wrapper.get('.sp-title-name h2').text()).toBe('Phase 4 delivery')
    expect(wrapper.get('.sp-title-name h2').text()).not.toContain(',')
    expect(wrapper.get('.sp-subtitle').text()).toBe(STACK_VIEW_COPY.builtOn('main', stack.nodes.length, shortOid(TRUNK_SHA, 'compact')))
    expect(wrapper.get('.sp-title').text()).toContain(STACK_VIEW_COPY.stackOverview)
    expect(wrapper.get('.sp-mode-row').text()).toContain(STACK_ROW_COPY.summary)
    expect(wrapper.get('[data-stack-build-preview]').text()).toBe(STACK_VIEW_COPY.restackBranches(1))
    const headerButtons = wrapper.findAllComponents(GcButton)
      .filter(button => wrapper.get('.sp-title .sp-tools').element.contains(button.element))
    expect(headerButtons.length).toBeGreaterThan(0)
    expect(headerButtons.filter((button) => button.props('variant') === 'primary')).toHaveLength(1)
    expect(wrapper.get('[data-stack-more]').attributes('aria-label')).toBe(STACK_VIEW_COPY.moreActions)
  })

  it('NGG-1721 renders compact branch columns, palette lanes, ref chips and selected detail fields', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const headers = wrapper.get('.sp-lanes').findAll('[role="columnheader"]')
    expect(headers.length).toBeGreaterThan(0)
    expect(headers.map((header) => header.text())).toEqual(['Graph', 'Branch', 'State', 'Pull request', 'Parent / base', 'Tip', '↑ / ↓'])
    const rows = wrapper.get('.sp-lanes').findAll('[data-branch]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(stack.nodes.length + 1)
    expect(rows[0]!.findAll('[role="gridcell"]')).toHaveLength(headers.length)
    expect(wrapper.get('.sp-branches-head').text()).toContain(STACK_VIEW_COPY.branchHint)
    expect(wrapper.get('.sp-lanes').findAllComponents(GcRefChip)).toHaveLength(rows.length)
    expect(wrapper.get('[data-branch="main"]').classes()).toContain('is-trunk')
    expect(wrapper.get('[data-branch="main"]').text()).toContain(STACK_VIEW_COPY.trunk)
    expect(wrapper.get('[data-branch="feature/a"]').classes()).toContain('is-selected')
    expect(wrapper.get('[data-branch="feature/a"]').text()).toContain(STACK_OUTCOME_LABELS.inSync)
    expect(wrapper.get('[data-branch="feature/a"] .stack-lane-graph__pr').text()).toBe(STACK_VIEW_COPY.noPullRequest)
    expect(wrapper.get('[data-branch="feature/a"]').find('.stack-lane-graph__parent').text()).toContain(shortOid(TRUNK_SHA, 'compact'))
    expect(wrapper.get('.sp-lanes').findAll('svg circle').length).toBeGreaterThan(0)
    expect(wrapper.get('.sp-lanes').findAll('svg path').length).toBeGreaterThan(0)
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).toContain(STACK_VIEW_COPY.aheadBehind)
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).toContain(STACK_VIEW_COPY.base)
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).toContain(STACK_VIEW_COPY.pullRequest)
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).toContain(STACK_VIEW_COPY.children)
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).toContain(STACK_VIEW_COPY.subtree)
  })

  it('NGG-1721 highlights the checked-out branch and shows its PR and CI in the table and rail', async () => {
    const binding = providerBinding(16, 'main')
    const stack = linearStackFixture({ nodes: [stackNode('feature/a', NODE_A_SHA, { providerBinding: binding })] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA,
      baseOid: TRUNK_SHA, tipOid: NODE_A_SHA, ahead: 4, behind: 0,
      filesChanged: 1, additions: 3, deletions: 1, commits: [], commitsTruncated: false,
      checkedOut: true, canAdoptTip: false, unavailable: null,
      pullRequest: { state: 'open', ciStatus: 'passed', reviewDecision: null, stale: false },
    } satisfies StackBranchSummary]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const row = wrapper.get('[data-branch="feature/a"]')
    expect(row.findAllComponents(GcRefChip).length).toBeGreaterThan(0)
    expect(row.findComponent(GcRefChip).props('tone')).toBe('head')
    expect(wrapper.findAll('.sp-lanes svg circle.is-current')).toHaveLength(1)
    expect(row.get('.stack-lane-graph__pr').text()).toBe(STACK_VIEW_COPY.pullRequestChip(16, 'open', 'CI'))
    expect(wrapper.get('[data-stack-selected-detail]').text()).toContain(STACK_VIEW_COPY.branchState)
    expect(wrapper.get('[data-stack-selected-detail]').text()).toContain(STACK_VIEW_COPY.pullRequestDetail(16, 'open', true))
    expect(wrapper.get('[data-stack-selected-detail]').text()).toContain('4 / 0')
  })

  it('NGG-1721 keeps unavailable PR facts neutral in the table and detail rail', async () => {
    const stack = linearStackFixture({ nodes: [stackNode('feature/a', NODE_A_SHA, { providerBinding: providerBinding(16, 'main') })] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    const row = wrapper.get('[data-branch="feature/a"]')
    expect(row.get('.stack-lane-graph__pr').text()).toBe('')
    expect(row.get('.stack-lane-graph__pr').getComponent(GcStatusPill).props('tone')).toBe('neutral')
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).not.toContain(STACK_ROW_COPY.prUnavailable)
    expect(wrapper.get('[data-stack-selected-detail] dl').findAllComponents(GcStatusPill).length).toBeGreaterThan(0)
    expect(wrapper.get('[data-stack-selected-detail] dl').findAllComponents(GcStatusPill).at(-1)?.props('tone')).toBe('neutral')

    mockCommands.readStackBranchSummaries.mockResolvedValue(ipcFailure())
    await store.readBranchSummaries(repoPath, stack)
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/a"] .stack-lane-graph__pr').text()).toBe('')
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).not.toContain(STACK_ROW_COPY.prUnavailable)

    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA,
      baseOid: TRUNK_SHA, tipOid: NODE_A_SHA, ahead: 4, behind: 0,
      filesChanged: 1, additions: 3, deletions: 1, commits: [], commitsTruncated: false,
      checkedOut: true, canAdoptTip: false, unavailable: null,
      pullRequest: { state: 'open', ciStatus: 'passed', reviewDecision: null, stale: true },
    } satisfies StackBranchSummary]))
    await store.readBranchSummaries(repoPath, stack)
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/a"] .stack-lane-graph__pr').text()).toBe('')
    expect(wrapper.get('[data-stack-selected-detail] dl').text()).not.toContain(STACK_ROW_COPY.prUnavailable)
    expect(useMessagesStore().items.some(item => item.text === STACK_ROW_COPY.prUnavailable)).toBe(true)
  })

  it('NGG-1721 saves an explicit stack title for cards and the main heading', async () => {
    let saved = linearStackFixture()
    mockCommands.listStacksForRepository.mockImplementation(async () => listing([saved]))
    mockCommands.updateStack.mockImplementation(async (_path: string, changed: Stack, displayName: string | null) => {
      saved = { ...changed, displayName }
      return ok(saved)
    })
    const { wrapper, toasts } = panel(liveTips([saved]))
    await flushPromises()

    expect(wrapper.get('.sp-title-name h2').text()).toBe(STACK_VIEW_COPY.unnamedStack)
    await wrapper.get('[data-stack-rename]').trigger('click')
    await wrapper.get('[data-stack-name-input]').setValue('   ')
    await wrapper.get('[data-stack-rename-save]').trigger('click')
    expect(useMessagesStore().items.filter(item => item.text === STACK_VIEW_COPY.nameRequired)).toHaveLength(1)
    expect(mockCommands.updateStack).not.toHaveBeenCalled()
    await wrapper.get('[data-stack-name-input]').setValue('Phase 4 delivery')
    await wrapper.get('[data-stack-rename-save]').trigger('click')
    await flushPromises()

    expect(mockCommands.updateStack).toHaveBeenCalledWith(repoPath, expect.objectContaining({ displayName: null }), 'Phase 4 delivery')
    expect(wrapper.get('.sp-title-name h2').text()).toBe('Phase 4 delivery')
    expect(wrapper.get('.sp-stack-card strong').text()).toBe('Phase 4 delivery')
    expect(wrapper.find('[data-stack-name-error]').exists()).toBe(false)

    mockCommands.updateStack.mockResolvedValueOnce(ipcFailure())
    await wrapper.get('[data-stack-rename]').trigger('click')
    await wrapper.get('[data-stack-name-input]').setValue('Unavailable rename')
    await wrapper.get('[data-stack-rename-save]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.text).toBe(STACK_VIEW_COPY.renameFailed)
    expect(wrapper.get('.sp-title-name h2').text()).toBe('Phase 4 delivery')
    expect(mockCommands.updateStack.mock.calls.length).toBeGreaterThan(0)
    expect(toasts.items.some(item => item.message === STACK_VIEW_COPY.renameFailed)).toBe(true)
  })

  it('NGG-1721 renames without submitting a concurrently edited stack payload', async () => {
    let saved = linearStackFixture()
    mockCommands.listStacksForRepository.mockImplementation(async () => listing([saved]))
    mockCommands.updateStack.mockImplementation(async (_path: string, cached: Stack, displayName: string | null) => {
      expect(saved.nodes.length).toBeGreaterThan(0)
      expect(cached.nodes.length).toBeGreaterThan(0)
      saved = { ...saved, nodes: [{ ...saved.nodes[0]!, tipOid: NODE_B_SHA }], displayName }
      expect(cached.nodes[0]?.tipOid).toBe(NODE_A_SHA)
      return ok(saved)
    })
    const { wrapper } = panel(liveTips([saved]))
    await flushPromises()

    await wrapper.get('[data-stack-rename]').trigger('click')
    await wrapper.get('[data-stack-name-input]').setValue('Concurrent edit')
    await wrapper.get('[data-stack-rename-save]').trigger('click')
    await flushPromises()

    expect(mockCommands.updateStack).toHaveBeenCalledWith(repoPath, expect.objectContaining({ displayName: null }), 'Concurrent edit')
    expect(saved.nodes[0]?.tipOid).toBe(NODE_B_SHA)
    expect(wrapper.get('.sp-title-name h2').text()).toBe('Concurrent edit')
  })

  it('NGG-2008 renders a trunk-only repository with the shared empty state', async () => {
    const stack = linearStackFixture({ nodes: [], edges: [] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    expect(wrapper.findAll('[data-stack-empty]')).toHaveLength(1)
    expect(wrapper.get('.sp-shell').classes()).not.toContain('is-trunk-only')
    expect(wrapper.find('.sp-restores-aside').exists()).toBe(true)
    expect(wrapper.get('[data-stack-empty]').text()).toContain(STACK_VIEW_COPY.trunkOnlyHeading)
    expect(wrapper.find('[data-stack-list-empty]').exists()).toBe(false)
    expect(wrapper.get('.sp-rail').findAll('[data-stack-id]')).toHaveLength(0)
    expect(wrapper.findAllComponents(GcEmptyState).find(empty => empty.attributes('data-stack-empty') !== undefined)?.props('heading')).toBe(true)
    expect(wrapper.get('[data-stack-empty] h2').text()).toBe(STACK_VIEW_COPY.trunkOnlyHeading)
    expect(wrapper.get('[data-stack-empty]').text()).toContain(STACK_VIEW_COPY.trunkOnlyDetail(stack.trunkBranch))
    const headers = [
      wrapper.get('.sp-rail').findComponent(GcSectionHeader),
      wrapper.get('.sp-main-content').findComponent(GcSectionHeader),
      wrapper.get('[data-stack-timeline]').findComponent(GcSectionHeader),
    ]
    expect(headers).toHaveLength(3)
    for (const header of headers) {
      expect(header.classes()).toEqual(expect.arrayContaining(STACK_COLUMN_HEADER_CLASSES.split(' ')))
    }
    expect(wrapper.get('[data-stack-empty]').findComponent(GcStackImportOffer).exists()).toBe(true)
    const actions = wrapper.get('[data-stack-empty]').findAllComponents(GcButton)
    expect(actions).toHaveLength(2)
    expect(actions.filter((button: VueWrapper<InstanceType<typeof GcButton>>) => button.props('variant') === 'primary')).toHaveLength(1)
    expect(wrapper.find('.sp-lanes').exists()).toBe(false)
    await wrapper.get('[data-stack-create]').trigger('click')
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(true)
    expect(wrapper.get('[data-stack-create-trunk]').element).toHaveProperty('value', stack.trunkBranch)
    await wrapper.get('[data-stack-import]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-stack-import-unavailable]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === STACK_VIEW_COPY.importUnavailable)).toHaveLength(1)
    await wrapper.setProps({ repoPath: null })
    await wrapper.setProps({ repoPath })
    await flushPromises()
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-import-unavailable]').exists()).toBe(false)
  })

  it('NGG-2008 keeps import review primary inside the trunk-only empty state', async () => {
    const stack = linearStackFixture({ nodes: [], edges: [] })
    const preview = graphiteImportPreviewFixture()
    expect(preview.stacks.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackImport.mockImplementation(async (_path: string, tool: string) =>
      ok(tool === GRAPHITE_TOOL ? preview : null))
    const { wrapper } = panel(liveTips([stack]))
    await vi.waitFor(() => expect(wrapper.find('[data-stack-open-import-preview]').exists()).toBe(true))
    await flushPromises()

    expect(wrapper.findAll('[data-stack-empty]')).toHaveLength(1)
    expect(wrapper.get('.sp-main-content').findAllComponents(GcSectionHeader).filter((header: VueWrapper<InstanceType<typeof GcSectionHeader>>) => header.props('title') === STACK_VIEW_COPY.stackOverview)).toHaveLength(1)
    expect(wrapper.get('[data-stack-empty]').findAll('[data-ui="stacks.import-offer"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-open-import-preview]')).toHaveLength(1)
    const actions = wrapper.get('[data-stack-empty]').findAllComponents(GcButton).filter((action: VueWrapper<InstanceType<typeof GcButton>>) => !action.props('unstyled'))
    expect(actions).toHaveLength(3)
    expect(actions.filter((action: VueWrapper<InstanceType<typeof GcButton>>) => action.attributes('data-stack-dismiss-import') !== undefined)).toHaveLength(1)
    expect(actions.filter((action: VueWrapper<InstanceType<typeof GcButton>>) => action.props('variant') === 'primary')).toHaveLength(1)
    expect(actions.find((action: VueWrapper<InstanceType<typeof GcButton>>) => action.attributes('data-stack-create') !== undefined)?.props('variant')).toBe('secondary')
    expect(actions.find((action: VueWrapper<InstanceType<typeof GcButton>>) => action.attributes('data-stack-open-import-preview') !== undefined)?.props('variant')).toBe('primary')
    expect(wrapper.find('.sp-restores-aside [data-stack-timeline]').exists()).toBe(true)
    expect(wrapper.find('.sp-restores-aside [data-stack-restore-points]').exists()).toBe(true)
  })

  it('NGG-1730 creates a named stack from selected local branches and reloads it', async () => {
    const created = linearStackFixture({
      id: 'created-stack', displayName: 'Delivery',
      nodes: [stackNode('feature/a', NODE_A_SHA)],
      edges: [stackEdge('feature/a', 'main', TRUNK_SHA)],
    })
    let persisted = false
    mockCommands.listStacksForRepository.mockImplementation(async () => listing(persisted ? [created] : []))
    mockCommands.createStack.mockImplementation(async () => {
      persisted = true
      return ok(created)
    })
    const { wrapper, store } = panel()
    await flushPromises()

    await wrapper.get('[data-stack-create]').trigger('click')
    await wrapper.get('[data-stack-create-name]').setValue('Delivery')
    await wrapper.get('[data-stack-create-trunk]').setValue('main')
    await wrapper.get('[data-stack-create-branch]').setValue('feature/a')
    await wrapper.get('[data-stack-create-save]').trigger('click')
    await flushPromises()

    expect(mockCommands.createStack).toHaveBeenCalledWith(repoPath, { displayName: 'Delivery', trunkBranch: 'main', initialBranch: 'feature/a' })
    expect(store.stateFor(repoPath).stacks).toEqual([created])
    expect(store.selectedStack(repoPath)?.id).toBe(created.id)
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(false)
  })

  it('NGG-1730 validates the name and shows typed duplicate failures without retrying', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.createStack.mockResolvedValue({
      status: 'error', error: {
        code: 'stack', message: 'branch belongs to another stack',
        refusal: { kind: 'stack', reason: 'branchInTwoStacks' },
      },
    })
    const { wrapper, store } = panel()
    await flushPromises()

    await wrapper.get('[data-stack-create]').trigger('click')
    await wrapper.get('[data-stack-create-save]').trigger('click')
    expect(wrapper.find('[data-stack-create-error]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === STACK_VIEW_COPY.createStackNameRequired)).toHaveLength(1)
    expect(mockCommands.createStack).not.toHaveBeenCalled()

    await wrapper.get('[data-stack-create-name]').setValue('Delivery')
    await wrapper.get('[data-stack-create-save]').trigger('click')
    await flushPromises()
    expect(mockCommands.createStack).toHaveBeenCalledTimes(1)
    expect(store.stateFor(repoPath).createError?.code).toBe('stack')
    expect(wrapper.find('[data-stack-create-error]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === STACK_VIEW_COPY.createStackDuplicate)).toBe(true)
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(true)
  })

  it('NGG-1730 keeps branch loss unavailable and never submits stale selections', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper, repository } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-create]').trigger('click')
    await wrapper.get('[data-stack-create-name]').setValue('Delivery')
    repository.$patch({ branchesLoaded: false })
    await flushPromises()

    expect(wrapper.find('[data-stack-create-unavailable]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-create-save]').attributes('disabled')).toBeDefined()
    expect(mockCommands.createStack).not.toHaveBeenCalled()
  })

  it('NGG-1730 renders a typed unavailable state when the repository disappears during creation', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.createStack.mockResolvedValue({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    const { wrapper, store } = panel()
    await flushPromises()

    await wrapper.get('[data-stack-create]').trigger('click')
    await wrapper.get('[data-stack-create-name]').setValue('Delivery')
    await wrapper.get('[data-stack-create-save]').trigger('click')
    await flushPromises()

    expect(store.stateFor(repoPath).createError?.code).toBe('repository_path_unavailable')
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-create-error]').exists()).toBe(false)
    expect(mockCommands.createStack).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.some(item => item.severity === 'error')).toBe(true)
    expect(await store.createStack(repoPath, 'Delivery', 'main', 'feature/a')).toBe(false)
    expect(mockCommands.createStack).toHaveBeenCalledTimes(1)
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).createError).toBeNull()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(true)
  })

  it('NGG-1730 closes a confirmed creation when reloading fails and does not invite a duplicate retry', async () => {
    const created = linearStackFixture({
      id: 'created-stack', displayName: 'Delivery',
      nodes: [stackNode('feature/a', NODE_A_SHA)],
      edges: [stackEdge('feature/a', 'main', TRUNK_SHA)],
    })
    mockCommands.listStacksForRepository
      .mockResolvedValueOnce(listing([]))
      .mockResolvedValueOnce(ipcFailure())
      .mockResolvedValueOnce(listing([created]))
    mockCommands.createStack.mockResolvedValue(ok(created))
    const { wrapper, store } = panel()
    const createAction = vi.spyOn(store, 'createStack')
    await flushPromises()

    await wrapper.get('[data-stack-create]').trigger('click')
    await wrapper.get('[data-stack-create-name]').setValue('Delivery')
    await wrapper.get('[data-stack-create-save]').trigger('click')
    await flushPromises()

    expect(store.stateFor(repoPath).loadState).toBe('error')
    expect(store.stateFor(repoPath).createError).toBeNull()
    expect(createAction).toHaveBeenCalledTimes(1)
    expect(await createAction.mock.results[0]?.value).toBe(true)
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(store.stateFor(repoPath).stacks).toHaveLength(1)
    expect(store.stateFor(repoPath).stacks).toEqual([created])
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(false)
    expect(mockCommands.createStack).toHaveBeenCalledTimes(1)
  })

  it('NGG-1721 marks a stored trunk-only stack unavailable when its trunk disappears', async () => {
    const stack = linearStackFixture({ nodes: [], edges: [] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const tips = new Map([...liveTips([stack])].filter(([branch]) => branch !== stack.trunkBranch))
    const { wrapper, repository, store } = panel(tips)
    await flushPromises()

    expect(wrapper.get('[data-stack-trunk-unavailable]').text()).toBe('')
    expect(useMessagesStore().items.filter(item => item.text === STACK_VIEW_COPY.trunkUnavailable)).toHaveLength(1)
    await store.reload(repoPath)
    await flushPromises()
    const warnings = useMessagesStore().items.filter(item => item.text === STACK_VIEW_COPY.trunkUnavailable)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.count).toBe(1)
    expect(wrapper.find('[data-stack-trunk-empty]').exists()).toBe(false)
    expect(wrapper.find('.sp-empty-bottom').exists()).toBe(false)

    repository.$patch({ branches: [makeBranch(stack.trunkBranch, TRUNK_SHA)], branchLoadError: { code: 'git', message: 'branch list unavailable' } })
    await flushPromises()
    expect(wrapper.get('[data-stack-trunk-unavailable]').text()).toBe('')
  })

  it('NGG-1721 shows repository unavailability without claiming the stack list is empty', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper } = panel()
    await wrapper.setProps({ repoPath: null })
    await flushPromises()

    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.repository.title)
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-empty]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-trunk-empty]').exists()).toBe(false)
    expect(wrapper.find('.sp-list-footer').exists()).toBe(false)
    expect(wrapper.find('.sp-list-head').exists()).toBe(false)
  })

  it('NGG-1721 hides cached stack facts after the repository load becomes unavailable', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    expect(wrapper.get('.sp-title-name h2').text()).toBe(STACK_VIEW_COPY.unnamedStack)
    store.stateFor(repoPath).loadState = 'error'
    store.stateFor(repoPath).loadError = { code: 'git', message: 'repository unavailable' }
    await flushPromises()

    expect(wrapper.find('.sp-title').exists()).toBe(false)
    expect(wrapper.find('.sp-lanes').exists()).toBe(false)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('.sp-list-head').exists()).toBe(false)
  })

  it('NGG-1721 records repository unavailability from a stack list load and clears it on recovery', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([stack]))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' } })
      .mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    store.stateFor(repoPath).stacks = []
    store.stateFor(repoPath).discoveryCandidates = [{ stack, overlappingStackIds: [] }]
    await flushPromises()
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('[data-stack-candidates]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-create]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(false)
    expect(wrapper.find('.sp-rail').exists()).toBe(false)

    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
  })

  it('NGG-1721 records repository unavailability from stack revision lookup until a load succeeds', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.stackRevision.mockResolvedValueOnce({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)

    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
  })

  it('NGG-1721 hides ready cached stacks when repository loading fails', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store, repository, toasts } = panel(liveTips([stack]))
    await flushPromises()

    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
    repository.$patch({ loadState: 'loading', error: null })
    await flushPromises()
    expect(wrapper.get('[data-stack-unavailable]').text()).toBe(STACK_COPY.idle)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    repository.$patch({ loadState: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' } })
    await flushPromises()

    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(wrapper.get('[data-repository-unavailable]').text()).toContain('Repository unavailable')
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('.sp-title').exists()).toBe(false)
    expect(wrapper.find('.sp-lanes').exists()).toBe(false)
    expect(wrapper.find('[data-stack-rename]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-build-preview]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
    expect(wrapper.find('.sp-inspector').exists()).toBe(false)
    expect(wrapper.find('[data-stack-candidates]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-create]').exists()).toBe(false)
    expect(wrapper.find('button').exists()).toBe(false)
    expect(wrapper.find('.sp-list-head').exists()).toBe(false)
    expect(toasts.items).toHaveLength(0)
  })

  it('NGG-1841 hides stack content after a generic repository load error', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper, store, repository } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-create]').trigger('click')
    store.stateFor(repoPath).discoveryCandidates = [{ stack: linearStackFixture(), overlappingStackIds: [] }]
    await flushPromises()
    expect(wrapper.find('[data-stack-candidates]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(true)

    repository.$patch({ loadState: 'error', error: { code: 'git', message: 'repository load failed' } })
    await flushPromises()

    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-rail').exists()).toBe(false)
    expect(wrapper.find('[data-stack-candidates]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-create]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-create-form]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-retry]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(STACK_COPY.idle)
    expect(wrapper.text()).not.toContain('repository load failed')
  })

  it('NGG-1841 renders session loss and publishes one stack load failure', async () => {
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([]))
    const { wrapper, store, tasks } = panel()
    await flushPromises()
    const messages = useMessagesStore()
    mockCommands.listStacksForRepository.mockResolvedValueOnce({ status: 'error',
      error: { code: 'repository_not_in_session', message: 'Stack session ended' } })

    await store.reload(repoPath)
    await flushPromises()

    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.repository.title)
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-rail').exists()).toBe(false)
    expect(tasks.failures.filter(failure => failure.message === 'Stack session ended')).toHaveLength(0)
    const entries = messages.items.filter(item => item.text === 'Stack session ended')
    expect(entries).toHaveLength(1)
    expect(entries[0]?.failure?.code).toBe('repository_not_in_session')
    expect(entries[0]?.count).toBe(1)
  })

  it('NGG-1841 renders repository session loss ahead of cached stack content', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, repository } = panel(liveTips([stack]))
    await flushPromises()
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)

    repository.$patch({ loadState: 'error', unavailableScope: 'repository',
      error: { code: 'repository_not_in_session', message: 'Repository session ended' } })
    await flushPromises()

    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.repository.title)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-rail').exists()).toBe(false)
  })

  it('NGG-1841 keeps scheduler-saturated stack loads queued until they succeed', async () => {
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([]))
    const { wrapper, store, tasks } = panel()
    await flushPromises()
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    let failLoad: ((result: { status: 'error'; error: IpcError }) => void) | undefined
    mockCommands.listStacksForRepository.mockImplementationOnce(() => new Promise(resolve => { failLoad = resolve }))
      .mockResolvedValueOnce(listing([]))

    const reload = store.reload(repoPath)
    expect(store.stateFor(repoPath).loadState).toBe('loading')
    expect(tasks.tasks.filter(task => task.subject === STACK_COPY.loading)).toHaveLength(1)
    expect(failLoad).toBeTypeOf('function')
    failLoad?.({ status: 'error', error: { code: 'scheduler_saturated', message: 'scheduler saturated' } })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.stateFor(repoPath).loadState).toBe('loading')
    expect(useMessagesStore().items.filter(item => item.text === 'scheduler saturated')).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await reload
    await flushPromises()

    expect(store.stateFor(repoPath).loadState).toBe('ready')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-retry]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('scheduler saturated')
    expect(tasks.failures.filter(failure => failure.message === 'scheduler saturated')).toHaveLength(0)
    const failures = useMessagesStore().items.filter(item => item.text === 'scheduler saturated')
    expect(failures).toHaveLength(0)
    expect(mockCommands.listStacksForRepository).toHaveBeenCalledTimes(3)
  })

  it('NGG-1841 publishes a stack failure when another message has the same text', async () => {
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([]))
    const { store } = panel()
    await flushPromises()
    const messages = useMessagesStore()
    messages.add({ key: 'other-failure', failure: { kind: 'message', code: 'other' },
      severity: 'error', source: 'Other operation', text: 'same failure' }, { toast: false })
    mockCommands.listStacksForRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'same failure' } })
    await store.reload(repoPath)
    await flushPromises()

    expect(messages.items.filter(item => item.text === 'same failure')).toHaveLength(2)
    expect(messages.items.filter(item => item.text === 'same failure' && item.failure?.code === 'git')).toHaveLength(1)
    expect(messages.items).toContainEqual(expect.objectContaining({
      text: 'same failure', failure: expect.objectContaining({ code: 'git' }),
    }))
  })

  it('updates one stack failure when the IPC code changes for the same operation', async () => {
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([]))
    const { store } = panel()
    await flushPromises()
    const messages = useMessagesStore()
    mockCommands.listStacksForRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'same failure' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'same failure' } })

    await store.reload(repoPath)
    await store.reload(repoPath)
    await flushPromises()

    const failures = messages.items.filter(item => item.text === 'same failure')
    expect(failures).toHaveLength(1)
    expect(failures[0]).toMatchObject({ count: 2, failure: { code: 'ipc' } })
  })

  it('NGG-1721 hides cached stack facts when the repository disappears during rename', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.updateStack.mockResolvedValue({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    const { wrapper, store, toasts } = panel(liveTips([stack]))
    await flushPromises()

    await wrapper.get('[data-stack-rename]').trigger('click')
    await wrapper.get('[data-stack-name-input]').setValue('Renamed')
    await wrapper.get('[data-stack-rename-save]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('.sp-title').exists()).toBe(false)
    expect(wrapper.find('[data-stack-rename]').exists()).toBe(false)
    expect(useMessagesStore().items).toContainEqual(expect.objectContaining({ severity: 'error', text: STACK_VIEW_COPY.renameFailed }))
    expect(toasts.items).toContainEqual(expect.objectContaining({ kind: 'error', message: STACK_VIEW_COPY.renameFailed }))
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.get('.sp-title-name h2').text()).toBe(STACK_VIEW_COPY.unnamedStack)
  })

  it('NGG-1721 hides cached stack facts when the repository disappears during reconciliation', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store, toasts } = panel(liveTips([stack]))
    await flushPromises()

    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
    mockCommands.reconcileStack.mockResolvedValueOnce({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    await store.reconcile(repoPath, stack)
    await flushPromises()

    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.code).toBe('repository_path_unavailable')
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('.sp-title').exists()).toBe(false)
    expect(wrapper.find('.sp-lanes').exists()).toBe(false)
    expect(wrapper.find('.sp-inspector').exists()).toBe(false)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.message).toBe('path vanished')

    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.get('.sp-title-name h2').text()).toBe(STACK_VIEW_COPY.unnamedStack)
  })

  it('NGG-1721 routes a missing repository from branch summaries to the shared unavailable state', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.readStackBranchSummaries.mockResolvedValueOnce({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    await store.readBranchSummaries(repoPath, stack)
    await flushPromises()

    expect(store.stateFor(repoPath).branchSummaryError?.code).toBe('repository_path_unavailable')
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('[data-stack-row-load-error]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.severity === 'error')).toBe(true)

    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
  })

  it('NGG-1721 keeps a typed branch summary rejection as repository unavailable', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.readStackBranchSummaries.mockRejectedValueOnce({ code: 'repository_path_unavailable', message: 'path vanished' })
    await store.readBranchSummaries(repoPath, stack)
    await flushPromises()

    expect(store.stateFor(repoPath).branchSummaryError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
  })

  it('NGG-1721 keeps unrelated branch summary failures outside repository availability', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.readStackBranchSummaries.mockResolvedValueOnce({
      status: 'error', error: { code: 'git', message: 'branch details unavailable' },
    })
    await store.readBranchSummaries(repoPath, stack)
    await flushPromises()

    expect(store.stateFor(repoPath).branchSummaryError?.code).toBe('git')
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-row-load-error]').exists()).toBe(false)
  })

  it('NGG-1721 routes a missing repository from provider projection to the shared unavailable state', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.getStackProviderProjection.mockResolvedValueOnce({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    await store.reload(repoPath)
    await flushPromises()

    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('.sp-inspector').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.severity === 'error')).toBe(true)

    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
  })

  it('NGG-1721 keeps unrelated provider projection failures out of repository availability', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.getStackProviderProjection.mockResolvedValueOnce({
      status: 'error', error: { code: 'provider', message: 'provider unavailable' },
    })
    await store.reload(repoPath)
    await flushPromises()

    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('provider unavailable')
  })

  it('NGG-1721 keeps malformed provider projection as a validation failure', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.getStackProviderProjection.mockResolvedValueOnce(ok({
      stackId: 'wrong-stack', nativeChildByBranch: {}, nativeChains: [], baseChains: [],
      changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
    }))
    await store.reload(repoPath)
    await flushPromises()

    const projectionFailures = useMessagesStore().items.filter(item => item.key === `stack-projection:${repoPath}`)
    expect(projectionFailures).toHaveLength(1)
    expect(projectionFailures[0]?.text).toBe(STACK_COPY.ipcFailed)
    expect(projectionFailures[0]?.count).toBe(1)
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
  })

  it('validates and publishes malformed provider projection in the owning store action', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { store, messages } = panel(liveTips([stack]))
    await flushPromises()

    mockCommands.getStackProviderProjection.mockResolvedValueOnce(ok({
      stackId: 'wrong-stack', nativeChildByBranch: {}, nativeChains: [], baseChains: [],
      changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
    }))
    const projection = await store.getStackProviderProjection(repoPath, stack, () => true)

    expect(projection).toBeNull()
    const failures = messages.items.filter(item => item.key === `stack-projection:${repoPath}`)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.text).toBe(STACK_COPY.ipcFailed)
    expect(failures[0]?.count).toBe(1)
  })

  it('NGG-1721 drops branch summary failure completed after a successful repository reload', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    let finishSummary: (result: { status: 'error'; error: IpcError }) => void = () => {
      throw new Error('Branch summary did not start')
    }
    mockCommands.readStackBranchSummaries.mockImplementationOnce(() => new Promise((resolve) => {
      finishSummary = resolve
    }))
    const reading = store.readBranchSummaries(repoPath, stack)
    await store.reload(repoPath)
    await flushPromises()
    finishSummary({ status: 'error', error: { code: 'repository_path_unavailable', message: 'old path failure' } })
    await reading
    await flushPromises()

    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(store.stateFor(repoPath).branchSummaryError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
  })

  it('NGG-1721 drops provider projection failure completed after a successful repository reload', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    let finishProjection: (result: { status: 'error'; error: IpcError }) => void = () => {
      throw new Error('Provider projection did not start')
    }
    mockCommands.getStackProviderProjection.mockImplementationOnce(() => new Promise((resolve) => {
      finishProjection = resolve
    }))
    await store.reload(repoPath)
    await flushPromises()
    await store.reload(repoPath)
    await flushPromises()
    finishProjection({ status: 'error', error: { code: 'repository_path_unavailable', message: 'old path failure' } })
    await flushPromises()

    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(true)
  })

  it('NGG-1721 drops a stack A reconciliation failure completed after stack B reloads', async () => {
    const first = linearStackFixture()
    const second = linearStackFixture({ id: 'stack-second', displayName: 'Second stack',
      nodes: [stackNode('feature/b', NODE_B_SHA)], edges: [stackEdge('feature/b', 'main', TRUNK_SHA)] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([first, second]))
    const { wrapper, store, toasts } = panel(liveTips([first, second]))
    await flushPromises()

    let finishReconciliation: (result: { status: 'error'; error: IpcError }) => void = () => {
      throw new Error('Reconciliation did not start')
    }
    mockCommands.reconcileStack.mockImplementationOnce(() => new Promise((resolve) => {
      finishReconciliation = resolve
    }))
    const reconciliation = store.reconcile(repoPath, first)
    await wrapper.get(`[data-stack-id="${second.id}"]`).trigger('click')
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).selectedStackId).toBe(second.id)
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()

    finishReconciliation({ status: 'error', error: { code: 'repository_path_unavailable', message: 'old path failure' } })
    await reconciliation
    await flushPromises()
    expect(store.stateFor(repoPath).reconciliationErrors[first.id]).toBeUndefined()
    expect(store.stateFor(repoPath).reconciliationPending[first.id]).toBeUndefined()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.findAll('.sp-stack-card')).toHaveLength(2)
    expect(toasts.items).toHaveLength(0)
  })

  it('NGG-1721 drops a create failure completed after a successful repository reload', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper, store } = panel()
    await flushPromises()

    let finishCreate: (result: { status: 'error'; error: IpcError }) => void = () => {
      throw new Error('Creation did not start')
    }
    mockCommands.createStack.mockImplementationOnce(() => new Promise((resolve) => {
      finishCreate = resolve
    }))
    const creating = store.createStack(repoPath, 'Delivery', 'main', 'feature/a')
    await store.reload(repoPath)
    finishCreate({ status: 'error', error: { code: 'repository_path_unavailable', message: 'old path failure' } })
    expect(await creating).toBe(false)
    await flushPromises()

    expect(store.stateFor(repoPath).createError).toBeNull()
    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
  })

  it('NGG-1721 keeps a typed create rejection as repository unavailable', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper, store } = panel()
    await flushPromises()

    mockCommands.createStack.mockRejectedValueOnce({ code: 'repository_path_unavailable', message: 'path vanished' })
    expect(await store.createStack(repoPath, 'Delivery', 'main', 'feature/a')).toBe(false)
    await flushPromises()

    expect(store.stateFor(repoPath).createError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
  })

  it('NGG-1721 drops a rename failure completed after a successful repository reload', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    let finishRename: (result: { status: 'error'; error: IpcError }) => void = () => {
      throw new Error('Rename did not start')
    }
    mockCommands.updateStack.mockImplementationOnce(() => new Promise((resolve) => {
      finishRename = resolve
    }))
    const renaming = store.renameStack(repoPath, stack, 'Renamed')
    await store.reload(repoPath)
    finishRename({ status: 'error', error: { code: 'repository_path_unavailable', message: 'old path failure' } })
    expect(await renaming).toBe(false)
    await flushPromises()

    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
  })

  it('NGG-1721 restores selected stack B after stack A loses the repository and a reload succeeds', async () => {
    const first = linearStackFixture()
    const second = linearStackFixture({
      id: 'stack-second', displayName: 'Second stack',
      nodes: [stackNode('feature/b', NODE_B_SHA)],
      edges: [stackEdge('feature/b', 'main', TRUNK_SHA)],
    })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([first, second]))
    const { wrapper, store, toasts } = panel(liveTips([first, second]))
    await flushPromises()

    let finishReconciliation: (result: { status: 'error'; error: IpcError }) => void = () => {
      throw new Error('Reconciliation did not start')
    }
    mockCommands.reconcileStack.mockImplementationOnce(() => new Promise((resolve) => {
      finishReconciliation = resolve
    }))
    const reconciliation = store.reconcile(repoPath, first)
    expect(store.stateFor(repoPath).reconciliationPending[first.id]).toBe(true)
    await wrapper.get(`[data-stack-id="${second.id}"]`).trigger('click')
    await flushPromises()

    expect(store.stateFor(repoPath).selectedStackId).toBe(second.id)
    expect(wrapper.get('.sp-title-name h2').text()).toBe(second.displayName)
    expect(wrapper.findAll('.sp-stack-card')).toHaveLength(2)

    finishReconciliation({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    await reconciliation
    await flushPromises()

    expect(store.stateFor(repoPath).reconciliationErrors[first.id]?.code).toBe('repository_path_unavailable')
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(store.stateFor(repoPath).selectedStackId).toBe(second.id)
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('.sp-stack-card').exists()).toBe(false)
    expect(wrapper.find('.sp-title').exists()).toBe(false)
    expect(wrapper.find('.sp-lanes').exists()).toBe(false)
    expect(wrapper.find('.sp-inspector').exists()).toBe(false)
    expect(wrapper.find('.sp-list-head').exists()).toBe(false)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.message).toBe('path vanished')

    expect(await store.createStack(repoPath, 'Delivery', 'main', 'feature/a')).toBe(false)
    expect(mockCommands.createStack).not.toHaveBeenCalled()

    await store.reconcile(repoPath, second)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)

    mockCommands.listStacksForRepository.mockResolvedValueOnce({
      status: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' },
    })
    await store.reload(repoPath)
    await flushPromises()
    expect(store.stateFor(repoPath).repositoryUnavailableError?.code).toBe('repository_path_unavailable')

    await store.reload(repoPath)
    await flushPromises()

    expect(store.stateFor(repoPath).repositoryUnavailableError).toBeNull()
    expect(store.stateFor(repoPath).reconciliationErrors[first.id]).toBeUndefined()
    expect(store.stateFor(repoPath).selectedStackId).toBe(second.id)
    expect(wrapper.find('[data-stack-unavailable]').exists()).toBe(false)
    expect(wrapper.get('.sp-title-name h2').text()).toBe(second.displayName)
    expect(wrapper.findAll('.sp-stack-card')).toHaveLength(2)
    expect(useMessagesStore().items.some(item => item.severity === 'error')).toBe(true)
  })

  it('NGG-1721 keeps restore operations on one row with relative time and expandable branch names', async () => {
    const stack = diamondStackFixture()
    const names = Array.from({ length: RESTORE_TEST_BRANCH_COUNT }, (_, index) => `feature/${index}`)
    const writtenAtUnixMs = Date.now() - RESTORE_TEST_AGE_SECONDS * MILLISECONDS_PER_SECOND
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([{
      operationId: 'restore-many', stackId: stack.id,
      branches: names.map((branchName) => ({ branchName, targetOid: NODE_A_SHA })),
      writtenAtUnixMs, status: { kind: 'restorable' },
    }]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const rows = wrapper.findAll('[data-stack-restore-point]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(1)
    const row = rows[0]!
    expect(row.get('.sp-restore-row').get('[data-stack-restore-action]').text()).toBe(STACK_COPY.undo)
    expect(row.get('time').text()).toBe(relativeShort(Math.floor(writtenAtUnixMs / MILLISECONDS_PER_SECOND), Date.now()))
    const disclosure = row.get('.sp-restore-disclosure')
    expect(disclosure.attributes('aria-expanded')).toBe('false')
    await disclosure.trigger('click')
    expect(disclosure.attributes('aria-expanded')).toBe('true')
    const branches = row.get('.sp-restore-branches').findAll('li')
    expect(names.length).toBeGreaterThan(0)
    expect(branches.length).toBeGreaterThan(0)
    expect(branches).toHaveLength(names.length)
    expect(row.get('.sp-restore-label').text()).toContain(STACK_COPY.nodeCount(names.length))
  })

  it('NGG-1721/2008 keeps operation details together and names the saved stack', async () => {
    const stack = diamondStackFixture({ id: 'opaque-imported-stack-id', displayName: 'Imported delivery' })
    const operation = stackOperationFixture({ stackId: stack.id })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([{
      operationId: operation.id, stackId: stack.id,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs, status: { kind: 'restorable' },
    }]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()
    store.rememberOperations(repoPath, [operation])
    await flushPromises()

    const rows = wrapper.findAll('[data-stack-timeline-operation]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(1)
    const row = rows[0]!
    expect(row.get('.sp-timeline-entry').text()).toContain(STACK_VIEW_COPY.completeOperation('Restack', 3))
    expect(row.get('.sp-timeline-entry').get('time').text()).toBe(relativeShort(Math.floor(operation.updatedAtUnixMs / MILLISECONDS_PER_SECOND), Date.now()))
    expect(row.get('.sp-timeline-entry').findAllComponents(GcButton).length).toBeGreaterThan(0)
    expect(row.get('[data-stack-timeline-undo]').classes()).toContain('sp-timeline-undo')
    expect(row.get('[data-stack-timeline-undo]').text()).toBe(STACK_VIEW_COPY.undoRestack)
    expect(row.get('.sp-timeline-entry').findAllComponents(GcButton).find((button: { attributes: (name: string) => string | undefined }) => button.attributes('data-stack-timeline-undo') !== undefined)?.props('size')).toBe('row')
    expect(row.get('.sp-timeline-entry').findAllComponents(GcButton).find((button: { attributes: (name: string) => string | undefined }) => button.attributes('data-stack-timeline-undo') !== undefined)?.props('variant')).toBe('ghost')
    expect(row.find('.sp-operation-branches').exists()).toBe(false)
    await row.get('.sp-timeline-entry').trigger('click')
    const branches = row.get('.sp-operation-branches').findAll('li')
    expect(branches.length).toBeGreaterThan(0)
    expect(branches.map((branch) => branch.text())).toEqual([
      'feature/b', 'feature/c', 'feature/join', `${STACK_VIEW_COPY.restorePointLabel} · ${stack.displayName}`,
    ])
    const restoreTitle = wrapper.get('[data-stack-restore-title]')
    expect(restoreTitle.text()).toBe(`${STACK_COPY.restorePointOperation} · ${stack.displayName}`)
    expect(restoreTitle.attributes('title')).toBe(`${stack.displayName} — ${operation.id}`)
    expect(restoreTitle.text()).not.toContain(stack.id)
    expect(wrapper.get('[data-stack-timeline]').text()).toContain(STACK_VIEW_COPY.restorePointNote)
  })

  it('NGG-2008 gives every undoable restack an explicit action', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()
    const operations = Array.from({ length: 5 }, (_, index) => stackOperationFixture({ id: `restack-${index}`, updatedAtUnixMs: index + 1 }))
    const latestSubmission = stackOperationFixture({ id: 'latest-submission', kind: 'submit', updatedAtUnixMs: operations.length + 1 })
    store.rememberOperations(repoPath, [...operations, latestSubmission])
    await flushPromises()
    const actions = wrapper.findAll('[data-stack-timeline-undo]')
    expect(actions).toHaveLength(operations.length)
    expect(actions.every(action => action.text() === STACK_VIEW_COPY.undoRestack)).toBe(true)
    expect(actions.filter(action => action.classes().includes('is-latest'))).toHaveLength(0)
  })

  it('NGG-2008 hides completed zero-branch restacks but keeps failed and paused ones', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    const { wrapper, store } = panel()
    await flushPromises()
    const completed = stackOperationFixture({ id: 'restack-with-branches', stackId: stack.id })
    const completedEmpty = stackOperationFixture({ id: 'completed-without-branches', stackId: stack.id, steps: [] })
    const failedEmpty = stackOperationFixture({ id: 'failed-without-branches', stackId: stack.id, state: { kind: 'failed', detail: 'replay failed' }, steps: [] })
    const pausedEmpty = stackOperationFixture({ id: 'paused-without-branches', stackId: stack.id, state: { kind: 'paused', pauses: [stackPause('feature/b')] }, steps: [] })
    store.rememberOperations(repoPath, [completed, completedEmpty, failedEmpty, pausedEmpty])
    await flushPromises()

    expect(completed.steps.length).toBeGreaterThan(0)
    expect(completedEmpty.steps).toHaveLength(0)
    expect(failedEmpty.steps).toHaveLength(0)
    expect(pausedEmpty.steps).toHaveLength(0)
    const rows = wrapper.findAll('[data-stack-timeline-operation]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(3)
    expect(rows.map((row) => row.attributes('data-stack-timeline-operation'))).toEqual(
      expect.arrayContaining([completed.id, failedEmpty.id, pausedEmpty.id]),
    )
    expect(wrapper.find('[data-stack-timeline-operation="completed-without-branches"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-stack-timeline-undo]')).toHaveLength(0)
  })

  it('NGG-1721 renders an unavailable time when a restore point timestamp is out of range', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([{
      operationId: 'restore-invalid-time', stackId: null,
      branches: [{ branchName: 'feature/a', targetOid: NODE_A_SHA }],
      writtenAtUnixMs: RESTORE_INVALID_TIMESTAMP, status: { kind: 'restorable' },
    }]))
    const { wrapper } = panel()
    await flushPromises()

    const time = wrapper.get('[data-stack-restore-point]').get('time')
    expect(time.text()).toBe('')
    expect(time.attributes('datetime')).toBeUndefined()
  })

  it('bounds cached and rendered stack operation history', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const operations = Array.from({ length: STACK_OPERATION_HISTORY_LIMIT + 4 }, (_, index) =>
      stackOperationFixture({
        id: `timeline-${index}`,
        stackId: stack.id,
        updatedAtUnixMs: index + 1,
      }),
    )
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()

    store.rememberOperations(repoPath, operations)
    await flushPromises()

    const retained = store.stateFor(repoPath).operationsByStack[stack.id] ?? []
    const rendered = wrapper.findAll('[data-stack-timeline-operation]')
    expect(operations.length).toBeGreaterThan(STACK_OPERATION_HISTORY_LIMIT)
    expect(retained.length).toBeGreaterThan(0)
    expect(retained).toHaveLength(STACK_OPERATION_HISTORY_LIMIT)
    expect(rendered.length).toBeGreaterThan(0)
    expect(rendered).toHaveLength(STACK_OPERATION_HISTORY_LIMIT)
    expect(rendered[0]?.attributes('data-stack-timeline-operation')).toBe(`timeline-${operations.length - 1}`)
    expect(rendered.at(-1)?.attributes('data-stack-timeline-operation')).toBe('timeline-4')
    expect(rendered[0]?.get('.sp-timeline-entry').findAll('button').length).toBeGreaterThan(0)
    expect(rendered[0]?.get('time').text()).toBe(relativeShort(Math.floor(operations.at(-1)!.updatedAtUnixMs / MILLISECONDS_PER_SECOND), Date.now()))
  })

  it('cancels a stale repository load before checking upstream merges', async () => {
    const oldStack = diamondStackFixture()
    const oldTips = liveTips([oldStack])
    const nextRepoPath = '/qa/gitvane-next'
    const nextTips = branchTipsFixture({ 'next/branch': NODE_B_SHA })
    const oldLoadResolver: {
      current: ((result: ReturnType<typeof listing>) => void) | null
    } = { current: null }
    const oldLoad = new Promise<ReturnType<typeof listing>>((resolve) => {
      oldLoadResolver.current = resolve
    })
    mockCommands.listStacksForRepository.mockImplementation(async (path: string) =>
      path === repoPath ? oldLoad : listing([]),
    )
    const pinia = createPinia()
    seedBranches(pinia, oldTips)
    const store = useStacksStore(pinia)
    const checkUpstreamMerges = vi.spyOn(store, 'checkUpstreamMerges').mockResolvedValue()
    const wrapper = mount(GcStackPanel, {
      props: { repoPath },
      global: { plugins: [pinia], stubs: { GcConflictResolutionPanel: true, Teleport: true } },
    })

    useRepositoryStore(pinia).$patch({ branches: [...nextTips].map(([name, targetSha]) => makeBranch(name, targetSha)) })
    await wrapper.setProps({ repoPath: nextRepoPath })
    await flushPromises()
    oldLoadResolver.current?.(listing([oldStack]))
    await flushPromises()

    expect(checkUpstreamMerges.mock.calls.length).toBeGreaterThan(0)
    expect(checkUpstreamMerges.mock.calls).toHaveLength(1)
    expect(checkUpstreamMerges).toHaveBeenCalledWith(nextRepoPath, nextTips)
    expect(checkUpstreamMerges).not.toHaveBeenCalledWith(repoPath, expect.anything())
  })

  it('loads provider projection through the stacks store', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel()

    await flushPromises()

    expect(store.getStackProviderProjection).toHaveBeenCalledWith(repoPath, expect.objectContaining({ id: stack.id }), expect.any(Function))
    wrapper.unmount()
  })

  it('labels the stack list for assistive technology', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    const { wrapper } = panel()
    await flushPromises()
    expect(STACK_LIST_LABEL).toBe('Stacks')
    expect(wrapper.get('[data-ui="stacks.list"]').attributes('aria-label')).toBe(STACK_LIST_LABEL)
  })
  it('explains how to find a stack when no import offer is available', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))

    const { wrapper } = panel()
    await flushPromises()

    expect(wrapper.find('[data-ui="stacks.import-offer"]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-empty]').get('h2').text()).toBe(STACK_VIEW_COPY.trunkOnlyHeading)
    expect(wrapper.get('[data-stack-empty]').text()).toContain(STACK_VIEW_COPY.noStacksReason)
  })

  it('shows frozen state beside the persisted branch', async () => {
    const frozenBranch = 'feature/a'
    const candidate = diamondStackFixture({ frozenBranches: [frozenBranch] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([candidate]))
    const { wrapper } = panel()
    await flushPromises()

    expect(wrapper.get(`[data-stack-frozen="${frozenBranch}"]`).text()).toBe(STACK_COPY.frozenBranch)
    expect(wrapper.findAll('[data-stack-frozen]')).toHaveLength(candidate.frozenBranches?.length ?? 0)
  })

  it('lists durable restore points with refusals even when no stack is selected', async () => {
    const operation = stackOperationFixture()
    const points = [
      {
        operationId: operation.id, stackId: operation.stackId,
        branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
        writtenAtUnixMs: operation.updatedAtUnixMs,
        status: { kind: 'restorable' },
      },
      {
        operationId: FOREIGN_OPERATION_ID, stackId: operation.stackId,
        branches: [{ branchName: 'feature/c', targetOid: NODE_B_SHA }],
        writtenAtUnixMs: null,
        status: { kind: 'refused', reason: 'stackChanged' },
      },
      {
        operationId: ALREADY_APPLIED_OPERATION_ID, stackId: operation.stackId,
        branches: [{ branchName: 'feature/d', targetOid: NODE_B_SHA }],
        writtenAtUnixMs: operation.updatedAtUnixMs,
        status: { kind: 'refused', reason: 'alreadyApplied' },
      },
    ]
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok(points))
    const { wrapper } = panel()
    await flushPromises()

    expect(wrapper.findAll('[data-stack-restore-point]')).toHaveLength(3)
    expect(wrapper.findAll('[data-stack-restore-action]')).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-restore-refused]')).toHaveLength(2)
    const changed = wrapper.get(`[data-stack-restore-point="${FOREIGN_OPERATION_ID}"] [data-stack-restore-refused]`)
    expect(wrapper.get(`[data-stack-restore-point="${FOREIGN_OPERATION_ID}"]`).getComponent(GcStatusPill).props('tone')).toBe('neutral')
    expect(changed.text()).toBe(STACK_COPY.restorePointStackChanged)
    expect(changed.text()).not.toContain(STACK_RESTORE_POINT_REFUSAL_COPY.stackChanged)
    expect(useMessagesStore().items.some(item => item.text === STACK_RESTORE_POINT_REFUSAL_COPY.alreadyApplied)).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === STACK_RESTORE_POINT_REFUSAL_COPY.stackChanged)).toBe(false)
    expect(wrapper.get('[data-stack-restore-point]').get('time').text()).toBe(relativeShort(Math.floor(operation.updatedAtUnixMs / MILLISECONDS_PER_SECOND), Date.now()))
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
  })

  it('confirms a restore point found after reload through restoreStackBackup', async () => {
    const operation = stackOperationFixture()
    const point = {
      operationId: operation.id, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs,
      status: { kind: 'restorable' },
    }
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([point]))
    mockCommands.restoreStackBackup.mockResolvedValue(ok(stackBackupRestoreFixture(operation.id, ['feature/b'])))
    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-restore-action]').trigger('click')
    expect(wrapper.find('[data-stack-restore-confirm]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-restore-confirm-action]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-restore-cancel]').exists()).toBe(true)
    await wrapper.get('[data-ui="stacks.restore-point.cancel"]').trigger('click')
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
    await wrapper.get('[data-stack-restore-action]').trigger('click')
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="stacks.restore-point.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.restoreStackBackup).toHaveBeenCalledTimes(1)
    expect(mockCommands.restoreStackBackup.mock.calls[0].slice(0, 2)).toEqual([repoPath, operation.id])
  })

  it('routes restore point confirmation failures to the message centre', async () => {
    const operation = stackOperationFixture()
    const point = {
      operationId: operation.id, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs,
      status: { kind: 'restorable' },
    }
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([point]))
    mockCommands.restoreStackBackup.mockResolvedValue(ipcFailure())
    const { wrapper } = panel()
    const messageCount = useMessagesStore().items.length
    await flushPromises()
    await wrapper.get('[data-stack-restore-action]').trigger('click')
    await wrapper.get('[data-ui="stacks.restore-point.confirm"]').trigger('click')
    await flushPromises()

    const failure = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failure).toBeDefined()
    expect(failure?.severity).toBe('error')
    expect(failure?.text).toBe(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failure?.text)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('refreshes the checkout for a restore point with a stale checkout refusal', async () => {
    const operation = stackOperationFixture()
    const point = {
      operationId: FOREIGN_OPERATION_ID, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs,
      status: { kind: 'refused', reason: STACK_RESTORE_POINT_CHECKOUT_STALE },
    }
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([point]))
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ok(stackCheckoutRefreshFixture(FOREIGN_OPERATION_ID, ['feature/b'])))
    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-restore-point-refresh]').trigger('click')
    expect(wrapper.find('[data-stack-restore-point-refresh-confirm]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-restore-point-refresh-confirm-action]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-restore-point-refresh-cancel]').exists()).toBe(true)
    await wrapper.get('[data-ui="stacks.restore-point-refresh.cancel"]').trigger('click')
    expect(mockCommands.refreshStackRestoreCheckouts).not.toHaveBeenCalled()
    await wrapper.get('[data-stack-restore-point-refresh]').trigger('click')
    await wrapper.get('[data-ui="stacks.restore-point-refresh.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.refreshStackRestoreCheckouts).toHaveBeenCalledTimes(1)
    expect(mockCommands.refreshStackRestoreCheckouts.mock.calls[0].slice(0, 2)).toEqual([repoPath, FOREIGN_OPERATION_ID])
  })

  it('routes restore point checkout refresh failures to the message centre', async () => {
    const operation = stackOperationFixture()
    const point = {
      operationId: FOREIGN_OPERATION_ID, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs,
      status: { kind: 'refused', reason: STACK_RESTORE_POINT_CHECKOUT_STALE },
    }
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([point]))
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ipcFailure())
    const { wrapper } = panel()
    const messageCount = useMessagesStore().items.length
    await flushPromises()
    await wrapper.get('[data-stack-restore-point-refresh]').trigger('click')
    await wrapper.get('[data-ui="stacks.restore-point-refresh.confirm"]').trigger('click')
    await flushPromises()

    const failure = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failure).toBeDefined()
    expect(failure?.severity).toBe('error')
    expect(failure?.text).toBe(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failure?.text)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('offers no refresh for a stale checkout in the main or current worktree and shows a hint instead', async () => {
    const operation = stackOperationFixture()
    const points = [
      {
        operationId: FOREIGN_OPERATION_ID, stackId: operation.stackId,
        branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
        writtenAtUnixMs: operation.updatedAtUnixMs,
        status: { kind: 'refused', reason: STACK_RESTORE_POINT_CHECKOUT_STALE_UNREFRESHABLE },
      },
    ]
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok(points))
    const { wrapper } = panel()
    await flushPromises()

    expect(wrapper.findAll('[data-stack-restore-point]')).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-restore-action]')).toHaveLength(0)
    expect(wrapper.findAll('[data-stack-restore-refused]')).toHaveLength(1)
    expect(useMessagesStore().items.some(item => item.text === STACK_RESTORE_POINT_REFUSAL_COPY.checkoutStaleUnrefreshable)).toBe(false)
    expect(wrapper.findAll('[data-stack-restore-point-refresh]')).toHaveLength(0)
    expect(mockCommands.refreshStackRestoreCheckouts).not.toHaveBeenCalled()
  })

  it('refreshes the stale worktree straight from a restore point refused as checkout stale', async () => {
    const operation = stackOperationFixture()
    const points = [
      {
        operationId: FOREIGN_OPERATION_ID, stackId: operation.stackId,
        branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
        writtenAtUnixMs: operation.updatedAtUnixMs,
        status: { kind: 'refused', reason: STACK_RESTORE_POINT_CHECKOUT_STALE },
      },
      {
        operationId: ALREADY_APPLIED_OPERATION_ID, stackId: operation.stackId,
        branches: [{ branchName: 'feature/d', targetOid: NODE_B_SHA }],
        writtenAtUnixMs: operation.updatedAtUnixMs,
        status: { kind: 'refused', reason: 'alreadyApplied' },
      },
    ]
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok(points))
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ok(stackCheckoutRefreshFixture(FOREIGN_OPERATION_ID, ['feature/b'])))
    const { wrapper } = panel()
    await flushPromises()

    expect(wrapper.findAll('[data-stack-restore-point]')).toHaveLength(2)
    expect(wrapper.findAll('[data-stack-restore-action]')).toHaveLength(0)
    expect(wrapper.findAll('[data-stack-restore-refused]')).toHaveLength(2)
    expect(useMessagesStore().items.some(item => item.text === STACK_RESTORE_POINT_REFUSAL_COPY.alreadyApplied)).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === STACK_RESTORE_POINT_REFUSAL_COPY.checkoutStale)).toBe(false)
    expect(wrapper.findAll('[data-stack-restore-point-refresh]')).toHaveLength(1)
    await wrapper.get('[data-stack-restore-point-refresh]').trigger('click')
    expect(mockCommands.refreshStackRestoreCheckouts).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="stacks.restore-point-refresh.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.refreshStackRestoreCheckouts).toHaveBeenCalledTimes(1)
    expect(mockCommands.refreshStackRestoreCheckouts.mock.calls[0].slice(0, 2)).toEqual([repoPath, FOREIGN_OPERATION_ID])
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
  })

  it('no push or provider write before confirm', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackSubmission.mockResolvedValue(ok(submissionPreviewFixture(stack)))
    mockCommands.confirmStackSubmission.mockResolvedValue(ok(submissionReceiptFixture()))
    const { wrapper } = panel()
    await flushPromises()

    await wrapper.get('[data-stack-submission-preview-open]').trigger('click')
    await flushPromises()
    expect(MUTATING_COMMANDS.length).toBeGreaterThan(0)
    expect(mockCommands.confirmStackSubmission).not.toHaveBeenCalled()
    expect(mutatingCalls()).toBe(0)

    await wrapper.get('[data-ui="stacks.submission.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.confirmStackSubmission).toHaveBeenCalledTimes(1)
    expect(mutatingCalls()).toBe(1)
  })

  it('confirm submits once and renders the receipt', async () => {
    const stack = diamondStackFixture()
    const receipt = submissionReceiptFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackSubmission.mockResolvedValue(ok(submissionPreviewFixture(stack)))
    mockCommands.confirmStackSubmission.mockResolvedValue(ok(receipt))
    const { wrapper } = panel()
    await flushPromises()

    await wrapper.get('[data-stack-submission-preview-open]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="stacks.submission.confirm"]').trigger('click')
    await flushPromises()

    expect(mockCommands.confirmStackSubmission).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-stack-submission-completed]').text()).toContain(STACK_COPY.submissionCompleted)
  })

  it('keeps the submission action label while preview generation runs as a Background task', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    let release: ((value: unknown) => void) | undefined
    mockCommands.previewStackSubmission.mockImplementation(() => new Promise((resolve) => { release = resolve }))
    const { wrapper } = panel()
    await flushPromises()

    const request = wrapper.get('[data-stack-submission-preview-open]')
    await request.trigger('click')

    expect(request.text()).toBe(STACK_COPY.submissionPreview)
    expect(request.attributes('disabled')).toBeDefined()
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    expect(useBackgroundTasksStore().tasks[0]?.kind).toBe('stack-submission-preview')
    release?.(ok(submissionPreviewFixture(stack)))
    await flushPromises()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('routes submission confirmation failures to the message centre', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackSubmission.mockResolvedValue(ok(submissionPreviewFixture(stack)))
    mockCommands.confirmStackSubmission.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: RAW_IPC_MESSAGE },
    })
    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-submission-preview-open]').trigger('click')
    await flushPromises()
    const messageCount = useMessagesStore().items.length
    await wrapper.get('[data-ui="stacks.submission.confirm"]').trigger('click')
    await flushPromises()

    const failures = useMessagesStore().items.filter(item => item.source === STACK_COPY.submissionConfirm)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.severity).toBe('error')
    expect(failures[0]?.text).toBe(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failures[0]?.text)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('cancel clears the submission preview through the store action', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackSubmission.mockResolvedValue(ok(submissionPreviewFixture(stack)))
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-submission-preview-open]').trigger('click')
    await flushPromises()
    expect(store.stateFor(repoPath).submissionPreviewState).toBe('ready')

    await wrapper.get('[data-ui="stacks.submission.cancel"]').trigger('click')

    expect(store.stateFor(repoPath).submissionPreview).toBeNull()
    expect(store.stateFor(repoPath).submissionPreviewState).toBe('idle')
  })

  it('a completed restack does not open or submit the submission preview', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    const { wrapper } = await appliedRestack()

    expect(mockCommands.previewStackSubmission).not.toHaveBeenCalled()
    expect(mockCommands.confirmStackSubmission).not.toHaveBeenCalled()
    expect(wrapper.find('[data-stack-submission-preview]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="stacks.submission.confirm"]').exists()).toBe(false)
  })

  it('renders every verdict and a before/after oid column for the diamond, mutating nothing until the single apply confirmation', async () => {
    const stack = diamondStackFixture()
    stack.nodes.push(stackNode('feature/side', NODE_B_SHA))
    stack.edges.push(stackEdge('feature/side', 'main', TRUNK_SHA))
    const preview = diamondPreviewAllVerdicts()
    const declaredVerdicts = Object.keys(STACK_NODE_VERDICT_LABELS)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(stackOperationFixture()))

    const { wrapper } = panel()
    await flushPromises()
    expect(stackRows(wrapper)).toHaveLength(stack.nodes.length)
    expect(stack.nodes.length).toBeGreaterThan(1)

    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    expect(mutatingCalls()).toBe(0)

    expect(declaredVerdicts.length).toBeGreaterThan(1)
    const verdictCounts = wrapper.findAll('[data-stack-verdict-count]')
    expect(verdictCounts).toHaveLength(declaredVerdicts.length)
    declaredVerdicts.forEach((verdict) => {
      const entry = verdictCounts.find((node) => node.attributes('data-stack-verdict-count') === verdict)
      expect(entry?.text()).toContain(STACK_NODE_VERDICT_LABELS[verdict as keyof typeof STACK_NODE_VERDICT_LABELS])
    })

    const beforeRows = wrapper.findAll('[data-stack-before]')
    expect(beforeRows).toHaveLength(stack.nodes.length)
    expect(wrapper.get('[data-stack-before="feature/b"]').text()).toContain(shortOid(NODE_B_SHA, 'compact'))
    expect(wrapper.get('[data-stack-after="feature/b"]').text()).toBe(shortOid(RESTACKED_B_SHA, 'compact'))
    expect(wrapper.get('[data-stack-after="feature/a"]').text()).toBe(STACK_COPY.previewUnchangedOid)
    expect(wrapper.get('[data-stack-after="feature/d"]').text()).toBe(STACK_COPY.previewUnchangedOid)
    expect(wrapper.find('[data-stack-preview-conflicts]').exists()).toBe(true)

    const collapseNode = preview.nodes.find((node) => node.branchName === 'feature/c')
    const collapse = collapseNode?.mergeBaseCollapse
    expect(collapse).toBeTruthy()
    const collapseBadge = wrapper.get('[data-stack-merge-base-collapse="feature/c"]')
    expect(collapseBadge.text()).toBe(STACK_COPY.mergeBaseCollapseBadge)
    expect(collapseBadge.attributes('title')).toBe(
      collapse?.recoveredAnchorOid === null || collapse?.recoveredAnchorOid === undefined
        ? STACK_COPY.mergeBaseCollapseUnresolved(collapse?.graphMergeBaseOid ?? '')
        : STACK_COPY.mergeBaseCollapseRecovered(collapse.graphMergeBaseOid, collapse.recoveredAnchorOid),
    )
    const nonCollapsedBranches = preview.nodes
      .filter((node) => node.branchName !== 'feature/c')
      .map((node) => node.branchName)
    expect(nonCollapsedBranches.length).toBeGreaterThan(0)
    nonCollapsedBranches.forEach((branchName) => {
      expect(wrapper.find(`[data-stack-merge-base-collapse="${branchName}"]`).exists()).toBe(false)
    })

    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(1)
    expect(mutatingCalls()).toBe(1)
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(false)
  })

  it('shows the live branch tip in the Before column when the preview omits an affected ref for an unchanged node', async () => {
    const stack = diamondStackFixture()
    const movedTip = 'f'.repeat(40)
    const preview = stackPreviewFixture(stack.id, [
      stackNodePreview('feature/a', 'unchanged'),
      stackNodePreview('feature/b', 'clean'),
      stackNodePreview('feature/c', 'clean'),
      stackNodePreview('feature/join', 'clean'),
      stackNodePreview('feature/d', 'unchanged'),
    ])
    preview.affectedRefs = preview.affectedRefs.filter((ref) => ref.refName !== 'refs/heads/feature/a')
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    const tips = liveTips([stack], { 'feature/a': movedTip })

    const { wrapper } = panel(tips)
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()

    expect(preview.affectedRefs.some((ref) => ref.refName === 'refs/heads/feature/a')).toBe(false)
    expect(movedTip).not.toBe(NODE_A_SHA)
    expect(wrapper.get('[data-stack-before="feature/a"]').text()).toContain(shortOid(movedTip, 'compact'))
  })

  it('gives each node row the preview verdict for its own branch, not a shared one', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))

    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()

    const rows = stackRows(wrapper)
    expect(rows.length).toBeGreaterThan(1)
    const verdictByBranch = new Map(preview.nodes.map((node) => [node.branchName, node.verdict]))
    rows.forEach((row) => {
      expect(row.props('verdict')).toBe(verdictByBranch.get(row.props('branchName') as string))
    })
    expect(new Set(rows.map((row) => row.props('verdict'))).size).toBeGreaterThan(1)
  })

  it('badges each node with the resolution tier its journalled step recorded, and none without one', async () => {
    const { wrapper, operation } = await appliedRestack()
    const journalled = new Map<string, StackResolutionTier>(
      operation.steps
        .map((step) => [step.branchName, step.resolution] as const)
        .filter((entry): entry is readonly [string, StackResolutionTier] => entry[1] !== null),
    )
    expect(journalled.size).toBeGreaterThan(1)
    expect(new Set(journalled.values()).size).toBeGreaterThan(1)

    const rows = stackHistoryRows(wrapper)
    expect(rows.length).toBeGreaterThan(journalled.size)
    rows.forEach((row) => {
      const branchName = row.props('branchName') as string
      expect(row.props('resolutionTier')).toBe(journalled.get(branchName) ?? null)
    })

    journalled.forEach((tier, branchName) => {
      const badge = wrapper.get(`[data-stack-resolution-tier="${branchName}"]`)
      expect(badge.text()).toBe(STACK_RESOLUTION_TIER_LABELS[tier])
      expect(badge.attributes('title')).toBe(STACK_RESOLUTION_TIER_EXPLAINERS[tier])
    })

    const unjournalled = rows
      .map((row) => row.props('branchName') as string)
      .filter((branchName) => !journalled.has(branchName))
    expect(unjournalled.length).toBeGreaterThan(0)
    unjournalled.forEach((branchName) => {
      expect(wrapper.find(`[data-stack-resolution-tier="${branchName}"]`).exists()).toBe(false)
    })
  })

  it('badges each node with the resolution provenance its journalled detail recorded, and none without one', async () => {
    const { wrapper, operation } = await appliedRestack()
    const journalled = new Map<string, StackResolutionDetail>(
      operation.steps
        .map((step) => [step.branchName, step.resolutionDetail] as const)
        .filter((entry): entry is readonly [string, StackResolutionDetail] =>
          entry[1] !== null && entry[1] !== undefined),
    )
    expect(journalled.size).toBeGreaterThan(0)

    const rows = stackHistoryRows(wrapper)
    expect(rows.length).toBeGreaterThan(journalled.size)
    rows.forEach((row) => {
      const branchName = row.props('branchName') as string
      expect(row.props('resolutionDetail')).toEqual(journalled.get(branchName) ?? null)
    })

    journalled.forEach((detail, branchName) => {
      const badge = wrapper.get(`[data-stack-resolution-provenance="${branchName}"]`)
      expect(badge.text()).toBe(STACK_RESOLUTION_PROVENANCE_LABELS[detail.provenance])
      expect(badge.attributes('title')).toBe(STACK_RESOLUTION_PROVENANCE_EXPLAINERS[detail.provenance])
    })

    const unjournalled = rows
      .map((row) => row.props('branchName') as string)
      .filter((branchName) => !journalled.has(branchName))
    expect(unjournalled.length).toBeGreaterThan(0)
    unjournalled.forEach((branchName) => {
      expect(wrapper.find(`[data-stack-resolution-provenance="${branchName}"]`).exists()).toBe(false)
    })
  })

  it('draws the before and after graphs from the preview edges, agreeing with the node verdicts', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))

    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()

    expect(preview.beforeEdges.length).toBeGreaterThan(1)
    expect(preview.afterEdges.length).toBeGreaterThan(1)
    expect(wrapper.find('[data-stack-preview-graphs]').exists()).toBe(true)

    const stackBranches = new Set(stack.nodes.map((node) => node.branchName))
    const scopedNodes = preview.nodes.filter((node) => stackBranches.has(node.branchName))
    const excludedNodes = preview.nodes.filter((node) => !stackBranches.has(node.branchName))
    expect(scopedNodes).toHaveLength(stack.nodes.length)
    expect(excludedNodes.map((node) => node.branchName)).toEqual(['feature/side'])
    const graphedBranches = new Set([
      ...preview.afterEdges.flatMap((edge) => [edge.childBranch, edge.parentBranch]),
      ...scopedNodes.map((node) => node.branchName),
    ])
    expect(graphedBranches.size).toBeGreaterThan(1)

    STACK_GRAPH_SIDES.forEach((side) => {
      const drawn = wrapper.get(`[data-stack-graph="${side}"]`)
      const sideEdges = side === 'before' ? preview.beforeEdges : preview.afterEdges
      expect(drawn.findAll('[data-stack-graph-node]')).toHaveLength(graphedBranches.size)
      expect(drawn.findAll('[data-stack-graph-edge-child]')).toHaveLength(sideEdges.length)
      scopedNodes.forEach((node) => {
        expect(drawn.get(`[data-stack-graph-node="${node.branchName}"]`).attributes('data-stack-graph-verdict'))
          .toBe(node.verdict)
      })
      excludedNodes.forEach((node) => {
        expect(drawn.find(`[data-stack-graph-node="${node.branchName}"]`).exists()).toBe(false)
      })
    })

    const afterGraph = wrapper.get('[data-stack-graph="after"]')
    const unresolvedBranches = preview.afterEdges.filter((edge) => edge.childOid === null).map((edge) => edge.childBranch)
    const joinEdges = preview.afterEdges.filter((edge) => !edge.primary)
    expect(unresolvedBranches.length).toBeGreaterThan(0)
    expect(joinEdges.length).toBeGreaterThan(0)
    unresolvedBranches.forEach((branchName) => {
      expect(afterGraph.get(`[data-stack-graph-node="${branchName}"]`).attributes('data-stack-graph-unresolved')).toBe('true')
    })
    expect(afterGraph.findAll('[data-stack-graph-edge-kind="join"]')).toHaveLength(joinEdges.length)
    expect(mutatingCalls()).toBe(0)
  })

  it('marks only the paused branches and wires continue to the paused node', async () => {
    const stack = diamondStackFixture()
    const pause = stackPause('feature/c')
    const paused = pausedStackOperationFixture([pause])
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
    mockCommands.applyStackRestack.mockResolvedValue(ok(paused))
    mockCommands.continueStackRestack.mockResolvedValue(ok(stackOperationFixture()))

    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()

    expect(store.stateFor(repoPath).operation?.state.kind).toBe('paused')
    const rows = stackRows(wrapper)
    expect(rows.length).toBeGreaterThan(1)
    const pausedFlags = rows.map((row) => ({
      branchName: row.props('branchName'),
      flag: row.attributes('data-stack-paused'),
    }))
    expect(pausedFlags.filter((entry) => entry.flag === 'true').map((entry) => entry.branchName)).toEqual([pause.branchName])
    expect(pausedFlags.filter((entry) => entry.flag === 'false').length).toBe(rows.length - 1)
    expect(wrapper.get('[data-stack-operation-state="paused"]').text()).toContain(STACK_COPY.operationPaused(pause.branchName))

    await wrapper.get('[data-stack-continue]').trigger('click')
    await flushPromises()
    expect(mockCommands.continueStackRestack).toHaveBeenCalledTimes(1)
    expect(mockCommands.continueStackRestack.mock.calls[0].slice(0, 3)).toEqual([repoPath, paused.id, pause.branchName])
    expect(store.stateFor(repoPath).operation?.state.kind).toBe('completed')
  })

  it('keeps the merge-base collapse badge after a continue clears the preview', async () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const collapsedBranch = 'feature/c'
    const collapse = preview.nodes.find((node) => node.branchName === collapsedBranch)?.mergeBaseCollapse
    expect(collapse).toBeTruthy()
    const expectedTitle = STACK_COPY.mergeBaseCollapseRecovered(
      collapse?.graphMergeBaseOid ?? '',
      collapse?.recoveredAnchorOid ?? '',
    )
    const journalled = [stackNodeMergeBaseCollapseFixture(collapsedBranch)]
    const pause = stackPause(collapsedBranch)
    const paused = stackOperationFixture({ state: { kind: 'paused', pauses: [pause] }, mergeBaseCollapses: journalled })
    const continued = stackOperationFixture({ mergeBaseCollapses: journalled })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(paused))
    mockCommands.continueStackRestack.mockResolvedValue(ok(continued))

    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.get(`[data-stack-merge-base-collapse="${collapsedBranch}"]`).attributes('title')).toBe(expectedTitle)

    await wrapper.get('[data-stack-continue]').trigger('click')
    await flushPromises()

    expect(store.stateFor(repoPath).preview).toBeNull()
    expect(store.stateFor(repoPath).operation?.mergeBaseCollapses).toHaveLength(journalled.length)
    expect(journalled.length).toBeGreaterThan(0)
    const badge = wrapper.get(`[data-stack-merge-base-collapse="${collapsedBranch}"]`)
    expect(badge.text()).toBe(STACK_COPY.mergeBaseCollapseBadge)
    expect(badge.attributes('title')).toBe(expectedTitle)

    const otherBranches = stackRows(wrapper)
      .map((row) => row.props('branchName') as string)
      .filter((branchName) => branchName !== collapsedBranch)
    expect(otherBranches.length).toBeGreaterThan(0)
    otherBranches.forEach((branchName) => {
      expect(wrapper.find(`[data-stack-merge-base-collapse="${branchName}"]`).exists()).toBe(false)
    })
  })

  // see NGG-427
  it.each([
    { anchorVerdict: 'declinedUpstreamPartiallyMerged', explain: STACK_COPY.anchorDeclinePartiallyMerged },
    { anchorVerdict: 'declinedUpstreamRebaseMerged', explain: STACK_COPY.anchorDeclineRebaseMerged },
  ] as const)('separates $anchorVerdict from a byte-identical content conflict pause', async ({ anchorVerdict, explain }) => {
    const stack = diamondStackFixture()
    const declinedBranch = 'feature/c'
    const conflictedBranch = 'feature/b'
    const declinedPause = stackPause(declinedBranch)
    const conflictedPause = stackPause(conflictedBranch)
    expect(declinedPause.reason).toBe(conflictedPause.reason)
    expect(declinedPause.conflictedPaths).toEqual(conflictedPause.conflictedPaths)
    expect(declinedPause.conflictedPaths.length).toBeGreaterThan(0)
    const declinedCollapse = stackMergeBaseCollapseFixture({
      recoveredAnchorOid: null,
      anchorVerdict,
    })
    const preview = stackPreviewFixture(stack.id, [
      stackNodePreview('feature/a', 'unchanged'),
      stackNodePreview(conflictedBranch, 'needsResolution'),
      stackNodePreview(declinedBranch, 'needsResolution', declinedCollapse),
    ])
    const paused = stackOperationFixture({
      state: { kind: 'paused', pauses: [declinedPause, conflictedPause] },
      mergeBaseCollapses: [stackNodeMergeBaseCollapseFixture(declinedBranch, {
        recoveredAnchorOid: null,
        anchorVerdict,
      })],
    })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.applyStackRestack.mockResolvedValue(ok(paused))

    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()

    const pauses = store.pausesFor(store.stateFor(repoPath).operation)
    expect(pauses).toHaveLength(2)
    const collapsedPreviewNodes = preview.nodes.filter((node) => node.mergeBaseCollapse !== null)
    expect(collapsedPreviewNodes).toHaveLength(1)

    await wrapper.get(`[data-stack-select-pause="${declinedBranch}"]`).trigger('click')
    await flushPromises()
    const notice = wrapper.get('[data-stack-pause-anchor-decline]')
    expect(notice.attributes('data-stack-pause-anchor-decline')).toBe(anchorVerdict)
    expect(notice.text()).toContain(STACK_COPY.anchorDeclineHeading)
    expect(notice.text()).toContain(explain(declinedCollapse.graphMergeBaseOid))
    expect(wrapper.get('[data-stack-pause-anchor-next-step]').text()).toBe(STACK_COPY.anchorDeclineNoReparent)
    expect(wrapper.find('[data-stack-pause-reparent-upstream-merge]').exists()).toBe(false)
    const declinedBadge = wrapper.get(`[data-stack-merge-base-collapse="${declinedBranch}"]`)
    expect(declinedBadge.attributes('data-stack-anchor-verdict')).toBe(anchorVerdict)
    expect(declinedBadge.text()).toBe(STACK_ANCHOR_VERDICT_LABELS[anchorVerdict])
    expect(declinedBadge.text()).not.toBe(STACK_COPY.mergeBaseCollapseBadge)

    await wrapper.get(`[data-stack-select-pause="${conflictedBranch}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-stack-pause-anchor-decline]').exists()).toBe(false)
    expect(wrapper.find(`[data-stack-merge-base-collapse="${conflictedBranch}"]`).exists()).toBe(false)
    expect(wrapper.find('[data-stack-continue]').exists()).toBe(true)
  })

  it('offers abort while running and retries a failed abort', async () => {
    const stack = diamondStackFixture()
    const running = stackOperationFixture({ state: { kind: 'running' } })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
    mockCommands.applyStackRestack.mockResolvedValue(ok(running))
    mockCommands.abortStackRestack
      .mockResolvedValueOnce(ipcFailure())
      .mockResolvedValue(ok(stackOperationFixture({ id: running.id, state: { kind: 'aborted' } })))

    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.get('[data-stack-operation-state="running"]').text()).toContain(STACK_OPERATION_STATE_LABELS.running)
    expect(wrapper.find('[data-stack-continue]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-abort]').exists()).toBe(true)

    const messageCount = useMessagesStore().items.length
    await wrapper.get('[data-stack-abort]').trigger('click')
    await flushPromises()
    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(1)
    expect(mockCommands.abortStackRestack).toHaveBeenLastCalledWith(repoPath, running.id, { queryKey: expect.any(String), sequence: expect.any(Number) })
    expect(store.stateFor(repoPath).operation?.state.kind).toBe('running')
    const failureEntry = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failureEntry?.severity).toBe('error')
    expect(failureEntry?.text).toContain(RAW_IPC_MESSAGE)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failureEntry?.text)
    expect(wrapper.find('[data-stack-abort]').exists()).toBe(true)

    await wrapper.get('[data-stack-abort]').trigger('click')
    await flushPromises()
    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(2)
    expect(mockCommands.abortStackRestack).toHaveBeenLastCalledWith(repoPath, running.id, { queryKey: expect.any(String), sequence: expect.any(Number) })
    expect(store.stateFor(repoPath).operation?.state.kind).toBe('aborted')
    expect(wrapper.find('[data-stack-operation-error]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-abort]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-cleanup]').exists()).toBe(false)
  })

  it('offers cleanup for an aborted operation discovered after reload', async () => {
    const stack = diamondStackFixture()
    const aborted = stackOperationFixture({ state: { kind: 'aborted' } })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.listRecoverableStackOperations
      .mockResolvedValueOnce(ok([aborted]))
      .mockResolvedValue(ok([]))
    mockCommands.abortStackRestack
      .mockResolvedValueOnce(ipcFailure())
      .mockResolvedValue(ok(aborted))

    const { wrapper, store } = panel()
    await flushPromises()
    expect(store.stateFor(repoPath).operation).toBeNull()
    expect(store.stateFor(repoPath).recoverableOperations).toHaveLength(1)
    await wrapper.get('[data-stack-review-recovery]').trigger('click')
    await flushPromises()
    await wrapper.get(`[data-stack-recovery-operation="${aborted.id}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-stack-cleanup]').text()).toBe(STACK_COPY.cleanUp)

    const messageCount = useMessagesStore().items.length
    await wrapper.get('[data-stack-cleanup]').trigger('click')
    await flushPromises()
    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(1)
    expect(mockCommands.abortStackRestack).toHaveBeenLastCalledWith(repoPath, aborted.id, { queryKey: expect.any(String), sequence: expect.any(Number) })
    const failureEntry = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failureEntry?.severity).toBe('error')
    expect(failureEntry?.text).toContain(RAW_IPC_MESSAGE)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failureEntry?.text)
    expect(wrapper.find('[data-stack-cleanup]').exists()).toBe(true)

    await wrapper.get('[data-stack-cleanup]').trigger('click')
    await flushPromises()
    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-stack-operation-error]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-cleanup]').exists()).toBe(false)
    expect(store.stateFor(repoPath).recoverableOperations).toHaveLength(0)
  })

  it('offers abort for a failed restack recovery', async () => {
    const stack = diamondStackFixture()
    const failed = stackOperationFixture({ state: { kind: 'failed', detail: 'replay failed' } })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
    mockCommands.applyStackRestack.mockResolvedValue(ok(failed))
    mockCommands.abortStackRestack.mockResolvedValue(ok(stackOperationFixture({ state: { kind: 'aborted' } })))

    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-stack-continue]').exists()).toBe(false)
    await wrapper.get('[data-stack-abort]').trigger('click')
    await flushPromises()
    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(1)
    expect(store.stateFor(repoPath).operation?.state.kind).toBe('aborted')
  })

  it('accepts completion from a failed restack recovery action', async () => {
    const stack = diamondStackFixture()
    const failed = stackOperationFixture({ state: { kind: 'failed', detail: 'completion write failed' } })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.listRecoverableStackOperations.mockResolvedValue(ok([failed]))
    mockCommands.abortStackRestack.mockResolvedValue(ok(stackOperationFixture({ state: { kind: 'completed' } })))

    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-review-recovery]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-stack-recovery-operation]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-stack-abort]').trigger('click')
    await flushPromises()

    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(1)
    expect(store.stateFor(repoPath).operation?.state.kind).toBe('completed')
    expect(wrapper.find('[data-stack-abort]').exists()).toBe(false)
  })

  it('renders the refusal copy for a refused apply instead of the raw IPC message', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
    mockCommands.applyStackRestack.mockResolvedValue(staleRefusal())

    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    const messageCount = useMessagesStore().items.length
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    await flushPromises()

    const failure = useMessagesStore().items.at(-1)
    const error = failure?.text ?? ''
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failure?.severity).toBe('error')
    expect(error).toContain(STACK_REFUSAL_COPY.restackPreviewStale)
    expect(error).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(error)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('restores the backup only after a single confirmation, and keeps the restack when the confirmation is declined', async () => {
    const { wrapper } = await appliedRestack()
    expect(mutatingCalls()).toBe(1)

    await wrapper.get('[data-stack-undo]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.undo-confirm"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo-confirm]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo-cancel]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(false)
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
    expect(mutatingCalls()).toBe(1)

    await wrapper.get('[data-ui="stacks.undo.cancel"]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo-restored]').exists()).toBe(false)
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
    expect(mutatingCalls()).toBe(1)
  })

  it('keeps undo confirmation open for retry after a restore failure', async () => {
    const { wrapper } = await appliedRestack()
    mockCommands.restoreStackBackup.mockResolvedValue(restoreRefusal('restackRestorePointMissing'))
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(false)
    expect((useMessagesStore().items.at(-1)?.text ?? '')).toContain(STACK_REFUSAL_COPY.restackRestorePointMissing)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(useMessagesStore().items.filter(item => item.source === STACK_COPY.undo)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(useMessagesStore().items.at(-1)?.text ?? '')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  // see NGG-426
  it('offers a confirmed worktree refresh when the undo is refused for a stale checkout', async () => {
    const { wrapper, operation } = await appliedRestack()
    mockCommands.restoreStackBackup.mockResolvedValue(staleCheckoutRefusal())
    const refresh = stackCheckoutRefreshFixture(operation.id, STALE_CHECKOUT_BRANCHES)
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue(ok(refresh))
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    const refusalEntry = useMessagesStore().items.at(-1)
    const refusal = refusalEntry?.text ?? ''
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(refusalEntry?.severity).toBe('error')
    expect(refusal).toContain(STACK_REFUSAL_COPY[STACK_STALE_CHECKOUT_REFUSAL])
    expect(refusal).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(refusal)

    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(true)
    expect(wrapper.get<HTMLButtonElement>('[data-stack-refresh-checkout]').element.disabled).toBe(false)
    await wrapper.get('[data-stack-refresh-checkout]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.refresh-checkout-confirm"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-refresh-checkout-confirm]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-refresh-checkout-cancel]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.refresh-checkout.body"]').exists()).toBe(true)
    expect(mockCommands.refreshStackRestoreCheckouts).not.toHaveBeenCalled()

    await wrapper.get('[data-ui="stacks.refresh-checkout.confirm"]').trigger('click')
    await flushPromises()

    expect(mockCommands.refreshStackRestoreCheckouts).toHaveBeenCalledTimes(1)
    expect(mockCommands.refreshStackRestoreCheckouts.mock.calls[0].slice(0, 2)).toEqual([repoPath, operation.id])
    expect(useMessagesStore().items.find(message => message.key === `stack:checkout-refresh:${repoPath}:${operation.id}`)?.text).toBe(STACK_COPY.refreshCheckoutDone(EXPECTED_STALE_CHECKOUT_COUNT))
    expect(useMessagesStore().items.at(-1)?.text)
      .toBe(STACK_COPY.refreshCheckoutDone(EXPECTED_STALE_CHECKOUT_COUNT))
    expect(wrapper.find('[data-stack-refresh-checkout-error]').exists()).toBe(false)

    mockCommands.restoreStackBackup.mockResolvedValue(ok(stackBackupRestoreFixture(
      operation.id,
      MOVED_UNDO_BRANCHES,
      UNMOVED_UNDO_BRANCHES,
    )))
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(true)
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-stack-refresh-checkout-done]').exists()).toBe(false)
  })

  it('leaves the worktree alone when the refresh confirmation is declined', async () => {
    const { wrapper } = await appliedRestack()
    mockCommands.restoreStackBackup.mockResolvedValue(staleCheckoutRefusal())
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()
    const refusalEntry = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(refusalEntry?.severity).toBe('error')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(refusalEntry?.text)
    await wrapper.get('[data-stack-refresh-checkout]').trigger('click')
    await wrapper.get('[data-ui="stacks.refresh-checkout.cancel"]').trigger('click')

    expect(wrapper.find('[data-ui="stacks.refresh-checkout.body"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-refresh-checkout]').exists()).toBe(true)
    expect(mockCommands.refreshStackRestoreCheckouts).not.toHaveBeenCalled()
  })

  it('shows every checkout outcome when a refresh stops after a partial write', async () => {
    const { wrapper, operation } = await appliedRestack()
    mockCommands.restoreStackBackup.mockResolvedValue(staleCheckoutRefusal())
    const messageCount = useMessagesStore().items.length
    mockCommands.refreshStackRestoreCheckouts.mockResolvedValue({
      status: 'error',
      error: {
        code: 'stack',
        message: 'unstructured engine message',
        refusal: {
          kind: 'stackCheckoutRefreshFailed',
          completedPaths: ['/worktrees/first'],
          failedPath: '/worktrees/second',
          untouchedPaths: ['/worktrees/third'],
        },
      },
    })

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-stack-refresh-checkout]').trigger('click')
    await wrapper.get('[data-ui="stacks.refresh-checkout.confirm"]').trigger('click')
    await flushPromises()

    const failures = useMessagesStore().items.slice(messageCount)
    const refreshFailure = failures[1]?.text
    expect(failures).toHaveLength(2)
    expect(failures.map(item => item.key)).toEqual([
      `stack-restore:${repoPath}:${operation.id}`,
      `stack:${repoPath}:checkout-refresh:${operation.id}`,
    ])
    expect(failures.map(item => item.severity)).toEqual(['error', 'error'])
    expect(failures[0]?.text).toBe(STACK_REFUSAL_COPY[STACK_STALE_CHECKOUT_REFUSAL])
    expect(refreshFailure).toContain('/worktrees/first')
    expect(refreshFailure).toContain('/worktrees/second')
    expect(refreshFailure).toContain('/worktrees/third')
    expect(refreshFailure).toContain('may have changed')
    expect(refreshFailure).not.toContain('unstructured engine message')
    expect(wrapper.find('[data-stack-refresh-checkout-error]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain('unstructured engine message')
    for (const failure of failures) expect(wrapper.text()).not.toContain(failure.text)
  })

  it('offers no worktree refresh for an undo refusal that is not a stale checkout', async () => {
    const { wrapper } = await appliedRestack()
    mockCommands.restoreStackBackup.mockResolvedValue(restoreRefusal('restackRestorePointMissing'))
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    const refusalEntry = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(refusalEntry?.severity).toBe('error')
    expect(refusalEntry?.text).toContain(STACK_REFUSAL_COPY.restackRestorePointMissing)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(refusalEntry?.text)
    expect(wrapper.find('[data-stack-refresh-checkout]').exists()).toBe(false)
  })

  it('counts only the refs that moved back, not every node the restore plan carried', async () => {
    const { wrapper, store, operation } = await appliedRestack()
    const restore = stackBackupRestoreFixture(operation.id, MOVED_UNDO_BRANCHES, UNMOVED_UNDO_BRANCHES)
    const moved = movedRefCount(restore)
    expect(moved).toBe(MOVED_UNDO_BRANCHES.length)
    expect(moved).toBeGreaterThan(0)
    expect(moved).toBeLessThan(restore.restoredRefs.length)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(restore))

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    expect(mockCommands.restoreStackBackup).toHaveBeenCalledTimes(1)
    expect(mockCommands.restoreStackBackup.mock.calls[0].slice(0, 2)).toEqual([repoPath, operation.id])
    expect(store.stateFor(repoPath).restore?.restoredRefs).toHaveLength(restore.restoredRefs.length)
    const notice = useMessagesStore().items.at(-1)?.text
    expect(notice).toBe(STACK_COPY.undoRestored(moved))
    expect(notice).not.toBe(STACK_COPY.undoRestored(restore.restoredRefs.length))
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-undo-error]').exists()).toBe(false)
  })

  it('says nothing moved when every ref in the restore plan was already at its pre-restack commit', async () => {
    const { wrapper, operation } = await appliedRestack()
    const restore = stackBackupRestoreFixture(operation.id, [], [...MOVED_UNDO_BRANCHES, ...UNMOVED_UNDO_BRANCHES])
    expect(restore.restoredRefs.length).toBeGreaterThan(0)
    expect(movedRefCount(restore)).toBe(0)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(restore))

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    expect(useMessagesStore().items.at(-1)?.text).toBe(STACK_COPY.undoRestoredNone)
  })

  it('keeps the restored notice on screen when the refresh after the undo fails', async () => {
    const { wrapper, operation } = await appliedRestack()
    const restore = stackBackupRestoreFixture(operation.id, MOVED_UNDO_BRANCHES)
    expect(restore.restoredRefs.length).toBeGreaterThan(0)
    expect(movedRefCount(restore)).toBe(restore.restoredRefs.length)
    mockCommands.restoreStackBackup.mockResolvedValue(ok(restore))
    mockCommands.listStacksForRepository.mockResolvedValue(ipcFailure())
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-stack-load-error]').exists()).toBe(false)
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    const failures = useMessagesStore().items.slice(messageCount)
    const loadFailure = failures.find(item => item.identity.subject === JSON.stringify([repoPath, 'load']))
    const restoreOutcome = failures.find(item => item.key === `stack-restore:${repoPath}:${operation.id}`)
    expect(failures).toHaveLength(2)
    expect(loadFailure?.severity).toBe('error')
    expect(loadFailure?.text).toBe(RAW_IPC_MESSAGE)
    expect(restoreOutcome?.severity).toBe('error')
    expect(restoreOutcome?.text).toBe(STACK_COPY.undoRestored(restore.restoredRefs.length))
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(loadFailure?.text)
    expect(wrapper.text()).not.toContain(restoreOutcome?.text)
  })

  it('blocks a new preview and a new apply while the undo is still in flight', async () => {
    const { wrapper, operation } = await appliedRestack()
    const restore = stackBackupRestoreFixture(operation.id, MOVED_UNDO_BRANCHES)
    let releaseRestore = (): void => {}
    mockCommands.restoreStackBackup.mockReturnValue(new Promise((resolve) => {
      releaseRestore = () => { resolve(ok(restore)) }
    }))

    let releasePreview = (): void => {}
    mockCommands.previewStackRestack.mockReturnValueOnce(new Promise((resolve) => {
      releasePreview = () => { resolve(ok(diamondPreviewAllVerdicts())) }
    }))
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(false)

    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.restoreStackBackup).toHaveBeenCalledTimes(1)
    releasePreview()
    await flushPromises()

    expect(wrapper.get('[data-stack-build-preview]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="stacks.restack.confirm"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await wrapper.get('[data-ui="stacks.restack.confirm"]').trigger('click')
    expect(mockCommands.previewStackRestack).toHaveBeenCalledTimes(2)
    expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(1)

    releaseRestore()
    await flushPromises()
    expect(wrapper.get<HTMLButtonElement>('[data-stack-build-preview]').element.disabled).toBe(false)
    expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(1)
  })

  it('routes every restore refusal to the message centre instead of the panel', async () => {
    const reasons = restoreRefusalReasons()
    const messages = reasons.map((reason) => STACK_RESTORE_REFUSAL_COPY[reason])
    expect(reasons).toHaveLength(EXPECTED_RESTORE_REFUSAL_COUNT)
    expect(reasons).toContain('restackRestorePointMissing')
    expect(reasons).toContain('restackRestoreTipDiverged')
    expect(new Set(messages).size).toBe(reasons.length)

    const { wrapper } = await appliedRestack()

    for (const reason of reasons) {
      mockCommands.restoreStackBackup.mockResolvedValue(restoreRefusal(reason))
      if (!wrapper.find('[data-ui="stacks.undo.body"]').exists()) {
        await wrapper.get('[data-stack-undo]').trigger('click')
      }
      useMessagesStore().clear()
      const messageCount = useMessagesStore().items.length
      await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
      await flushPromises()

      const failureEntry = useMessagesStore().items.at(-1)
      const failure = failureEntry?.text ?? ''
      expect(useMessagesStore().items).toHaveLength(messageCount + 1)
      expect(failureEntry?.severity).toBe('error')
      expect(failure).toContain(STACK_RESTORE_REFUSAL_COPY[reason])
      expect(failure).not.toContain(RAW_IPC_MESSAGE)
      expect(wrapper.find('[role="alert"]').exists()).toBe(false)
      expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
      expect(wrapper.text()).not.toContain(failure)
      expect(wrapper.find('[data-stack-undo-restored]').exists()).toBe(false)
      expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(true)
      expect(wrapper.find('[data-stack-undo]').exists()).toBe(false)
    }

    expect(mockCommands.restoreStackBackup).toHaveBeenCalledTimes(reasons.length)
  })

  const operationKinds = Object.keys(STACK_OPERATION_STATE_LABELS).filter(isOperationStateKind)

  it('covers every declared undo operation state', () => {
    expect([...operationKinds].sort()).toEqual([
      'aborted', 'completed', 'failed', 'paused', 'planned', 'running',
    ])
    expect(STACK_UNDOABLE_OPERATION_STATES.length).toBeGreaterThan(0)
    expect(operationKinds.length).toBeGreaterThan(STACK_UNDOABLE_OPERATION_STATES.length)
  })

  it.each(operationKinds)('offers undo only when the applied operation is %s', async (kind) => {
    const operation = stackOperationFixture({ state: operationState(kind) })
    const { wrapper, store } = await appliedRestack(operation)

    expect(mockCommands.applyStackRestack).toHaveBeenCalledTimes(1)
    expect(store.stateFor(repoPath).operation).toEqual(operation)
    expect(wrapper.find(`[data-stack-operation-state="${kind}"]`).exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo]').exists())
      .toBe(STACK_UNDOABLE_OPERATION_STATES.includes(kind))
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(false)
    expect(mockCommands.restoreStackBackup).not.toHaveBeenCalled()
  })

  it('raises the upstream-merge banner from its own load and opens a preview without mutating anything', async () => {
    const stack = diamondStackFixture()
    const tips = liveTips([stack])
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))

    const probes = stackUpstreamMergeProbes(stack, tips)
    expect(probes.length).toBeGreaterThan(0)

    const { wrapper } = panel(tips)
    await flushPromises()

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(1)
    const banner = wrapper.get('[data-ui="stacks.upstream-merge-banner"]')
    expect(banner.get('[data-stack-upstream-merge-kind]').text()).toBe(STACK_COPY.upstreamMergeBannerHeading)
    expect(banner.get(`[data-stack-upstream-merge-child="${probes[0].edge.childBranch}"]`).text())
      .toBe(STACK_COPY.upstreamMergeBannerBody(probes[0].edge.parentBranch, probes[0].upstreamBranch, probes[0].edge.childBranch))
    expect(probes[0].edge.parentBranch).not.toBe(probes[0].upstreamBranch)
    expect(mutatingCalls()).toBe(0)

    await banner.get('[data-stack-review-upstream-merge]').trigger('click')
    await flushPromises()
    expect(mockCommands.previewStackRestack).toHaveBeenCalledTimes(1)
    expect(mutatingCalls()).toBe(0)
    expect(wrapper.find('[data-ui="stacks.restack-preview"]').exists()).toBe(true)
  })

  it('shows the merge banner only after selecting its stack and renders its preview against it', async () => {
    const stackOne = diamondStackFixture()
    const altParentSha = 'd'.repeat(40)
    const altChildSha = 'e'.repeat(40)
    const stackTwo = diamondStackFixture({
      id: 'stack-second',
      nodes: [stackNode('alt/a', altParentSha), stackNode('alt/b', altChildSha)],
      edges: [stackEdge('alt/a', 'main', TRUNK_SHA), stackEdge('alt/b', 'alt/a', altParentSha)],
    })
    const tips = liveTips([stackOne, stackTwo])
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stackOne, stackTwo]))
    const preview = stackPreviewFixture(stackTwo.id, [
      stackNodePreview('alt/a', 'unchanged'), stackNodePreview('alt/b', 'clean'),
    ])
    preview.affectedRefs = stackTwo.nodes.map((node) => ({
      refName: `refs/heads/${node.branchName}`, currentOid: node.tipOid,
      proposedOid: node.branchName === 'alt/b' ? RESTACKED_B_SHA : node.tipOid,
    }))
    preview.beforeEdges = stackTwo.edges.map((edge) => ({
      childBranch: edge.childBranch, parentBranch: edge.parentBranch, primary: edge.primary,
      childOid: edge.childBranch === 'alt/a' ? altParentSha : altChildSha,
    }))
    preview.afterEdges = preview.beforeEdges.map((edge) => ({
      ...edge, childOid: edge.childBranch === 'alt/b' ? RESTACKED_B_SHA : edge.childOid,
    }))
    mockCommands.previewStackRestack.mockResolvedValue(ok(preview))
    mockCommands.detectStackMerge.mockImplementation(async (_repoPath: string, parentTipOid: string) =>
      ok(parentTipOid === altParentSha ? mergedDetectionFixture() : { kind: 'notMerged' }))

    const { wrapper, store } = panel(tips)
    await flushPromises()

    expect(store.stateFor(repoPath).selectedStackId).toBe(stackOne.id)
    expect(store.stateFor(repoPath).upstreamMergeBanner?.stackId).toBe(stackTwo.id)
    const beforeRows = wrapper.findAll('[data-stack-node]').map((row) => row.attributes('data-stack-node'))
    expect(new Set(beforeRows)).toEqual(new Set(stackOne.nodes.map((node) => node.branchName)))
    expect(wrapper.find('[data-stack-review-upstream-merge]').exists()).toBe(false)
    expect(mockCommands.previewStackRestack).not.toHaveBeenCalled()
    await wrapper.get(`[data-stack-id="${stackTwo.id}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="stacks.upstream-merge-banner"]').text()).toContain('alt/b')

    await wrapper.get('[data-stack-review-upstream-merge]').trigger('click')
    await flushPromises()

    const afterRows = wrapper.findAll('[data-stack-node]').map((row) => row.attributes('data-stack-node'))
    expect(afterRows.length).toBeGreaterThan(0)
    expect(store.stateFor(repoPath).selectedStackId).toBe(stackTwo.id)
    expect(mockCommands.previewStackRestack).toHaveBeenCalledWith(repoPath, stackTwo, null)
    expect(new Set(afterRows)).toEqual(new Set(stackTwo.nodes.map((node) => node.branchName)))
    expect(wrapper.find('[data-ui="stacks.restack-preview"]').exists()).toBe(true)
    expect(mutatingCalls()).toBe(0)
  })

  it('names the unmatched commits when the upstream branch was only partly merged', async () => {
    const stack = diamondStackFixture()
    const tips = liveTips([stack])
    const detection = partiallyMergedDetectionFixture()
    expect(detection.kind).toBe('partiallyMerged')
    const unmatched = detection.kind === 'partiallyMerged' ? detection.unmatchedBranchCommits.length : 0
    expect(unmatched).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(detection))

    const probes = stackUpstreamMergeProbes(stack, tips)
    expect(probes.length).toBeGreaterThan(0)

    const { wrapper } = panel(tips)
    await flushPromises()

    const banner = wrapper.get('[data-ui="stacks.upstream-merge-banner"]')
    expect(banner.get('[data-stack-upstream-merge-kind]').attributes('data-stack-upstream-merge-kind')).toBe(detection.kind)
    expect(banner.get('[data-stack-upstream-merge-kind]').text()).toBe(STACK_COPY.upstreamMergePartialHeading)
    expect(banner.get(`[data-stack-upstream-merge-child="${probes[0].edge.childBranch}"]`).text())
      .toBe(STACK_COPY.upstreamMergePartialBody(probes[0].edge.parentBranch, probes[0].upstreamBranch, probes[0].edge.childBranch, unmatched))
    expect(banner.find('[data-stack-reparent-upstream-merge]').exists()).toBe(false)
    expect(mutatingCalls()).toBe(0)
  })

  it('reparents onto the merged upstream from the banner, with the tip recorded before the parent branch was deleted', async () => {
    const stack = deletedParentStack()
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
    expect(stackUpstreamMergeProbes(persisted, tips)).toHaveLength(0)
    mockCommands.listStacksForRepository.mockResolvedValueOnce(listing([stack]))
    mockCommands.listStacksForRepository.mockResolvedValue(listing([persisted]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))
    mockCommands.reparentStackOntoMergedUpstream.mockResolvedValue(ok(persisted))

    const { wrapper } = panel(tips)
    await flushPromises()

    const action = wrapper.get('[data-ui="stacks.upstream-merge-banner"]').get('[data-stack-reparent-upstream-merge]')
    expect(action.text()).toBe(STACK_COPY.upstreamMergeReparentAction(probe.edge.childBranch, probe.upstreamBranch))

    await action.trigger('click')
    await flushPromises()

    expect(mockCommands.reparentStackOntoMergedUpstream).toHaveBeenCalledWith(
      repoPath, stack.id, probe.edge, probe.upstreamBranch, NODE_A_SHA, mergedDetectionFixture(),
    )
    expect(wrapper.find('[data-ui="stacks.upstream-merge-banner"]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-reparent-upstream-merge-done]').text())
      .toBe(STACK_COPY.upstreamMergeReparented(reparented.childBranch, reparented.parentBranch))
    expect(wrapper.find('[data-stack-reparent-upstream-merge-error]').exists()).toBe(false)
  })

  it('renders each reparent refusal in its own copy instead of the raw IPC message', async () => {
    const reasons = reparentRefusalReasons()
    expect(reasons.length).toBeGreaterThanOrEqual(EXPECTED_REPARENT_REFUSAL_COUNT)
    const rendered = new Set<string>()
    const stack = deletedParentStack()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok(mergedDetectionFixture()))
    const { wrapper, messages } = panel(deletedParentTips(stack))
    await flushPromises()

    for (const reason of reasons) {
      mockCommands.reparentStackOntoMergedUpstream.mockResolvedValue(reparentRefusal(reason))
      messages.clear()
      const messageCount = messages.items.length
      await wrapper.get('[data-stack-reparent-upstream-merge]').trigger('click')
      await flushPromises()

      expect(messages.items).toHaveLength(messageCount + 1)
      expect(wrapper.find('[data-stack-reparent-upstream-merge-error]').exists()).toBe(false)
      const entry = messages.items.find(item => item.detail === STACK_REFUSAL_COPY[reason])
      expect(entry?.severity).toBe('error')
      const message = `${entry?.text ?? ''} ${entry?.detail ?? ''}`
      expect(message).toContain(STACK_COPY.upstreamMergeReparentFailed)
      expect(message).toContain(STACK_REFUSAL_COPY[reason])
      expect(message).not.toContain(RAW_IPC_MESSAGE)
      expect(wrapper.find('[role="alert"]').exists()).toBe(false)
      expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
      expect(wrapper.text()).not.toContain(entry?.text)
      expect(wrapper.find('[data-ui="stacks.upstream-merge-banner"]').exists()).toBe(true)
      rendered.add(message)
    }

    expect(rendered.size).toBe(reasons.length)
  })

  it('resumes the merge scan after the banner is dismissed instead of leaving the rest unchecked', async () => {
    const stack = diamondStackFixture()
    const tips = liveTips([stack])
    const probes = stackUpstreamMergeProbes(stack, tips)
    const bannerIndex = probes.findIndex((probe) => probe.parentTipOid === NODE_B_SHA)
    expect(probes.length).toBeGreaterThan(2)
    expect(bannerIndex).toBeGreaterThan(0)
    expect(bannerIndex).toBeLessThan(probes.length - 1)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockImplementation(async (_repoPath: string, parentTipOid: string) =>
      ok(parentTipOid === NODE_B_SHA ? mergedDetectionFixture() : { kind: 'notMerged' }))

    const { wrapper } = panel(tips)
    await flushPromises()

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(bannerIndex + 1)
    expect(wrapper.find('[data-ui="stacks.upstream-merge-banner"]').exists()).toBe(true)

    await wrapper.get('[data-stack-dismiss-upstream-merge]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-ui="stacks.upstream-merge-banner"]').exists()).toBe(false)
    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)
    expect(mutatingCalls()).toBe(0)
  })

  it('offers a retry for a failed merge check and re-issues only the probes that never resolved', async () => {
    const stack = diamondStackFixture()
    const tips = liveTips([stack])
    const probes = stackUpstreamMergeProbes(stack, tips)
    expect(probes.length).toBeGreaterThan(1)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue({ status: 'error' as const, error: { code: 'ipc' as const, message: 'merge probe failed' } })

    const { wrapper, messages } = panel(tips)
    await flushPromises()

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length)
    expect(wrapper.find('[data-stack-upstream-merge-error]').exists()).toBe(false)

    expect(wrapper.find('[data-stack-retry-upstream-merge]').exists()).toBe(false)
    const failures = messages.items.filter(item => item.text === 'merge probe failed')
    expect(failures).toHaveLength(probes.length)
    for (const failure of failures) await failure.action?.run()
    await flushPromises()

    expect(mockCommands.detectStackMerge).toHaveBeenCalledTimes(probes.length * 2)
    expect(wrapper.find('[data-stack-upstream-merge-error]').exists()).toBe(false)
  })

  it('says when the merge scan did not cover every stack and clears the notice once it does', async () => {
    const stack = diamondStackFixture()
    const tips = liveTips([stack])
    const probes = stackUpstreamMergeProbes(stack, tips)
    expect(probes.length).toBeGreaterThan(1)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.detectStackMerge.mockResolvedValue(ok({ kind: 'notMerged' }))

    const { wrapper, store } = panel(tips)
    await flushPromises()

    expect(wrapper.find('[data-stack-upstream-merge-incomplete]').exists()).toBe(false)
    store.stateFor(repoPath).upstreamMergeScanIncomplete = true
    await flushPromises()

    expect(wrapper.find('[data-stack-upstream-merge-incomplete]').exists()).toBe(false)

    await wrapper.get('[data-stack-continue-upstream-merge-scan]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-stack-upstream-merge-incomplete]').exists()).toBe(false)
    expect(mutatingCalls()).toBe(0)
  })

  it('lists unfinished and resumable operations separately behind the recovery banner', async () => {
    const stack = diamondStackFixture()
    const incomplete = stackOperationFixture({ id: 'op-incomplete', state: { kind: 'running' } })
    const recoverable = stackOperationFixture({ id: 'op-recoverable', state: { kind: 'planned' } })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.listIncompleteStackOperations.mockResolvedValue(ok([incomplete]))
    mockCommands.listRecoverableStackOperations.mockResolvedValue(ok([recoverable]))
    mockCommands.abortStackRestack.mockResolvedValue(ok(stackOperationFixture({ state: { kind: 'aborted' } })))

    const { wrapper } = panel()
    await flushPromises()

    const recoveryBanner = wrapper.get('[data-ui="stacks.recovery-banner"]')
    expect(recoveryBanner.get('[data-stack-recovery-count]').text()).toBe(STACK_COPY.recoveryBannerBody(2))
    await recoveryBanner.get('[data-stack-review-recovery]').trigger('click')
    await flushPromises()

    const entries = wrapper.findAll('[data-stack-recovery-operation]')
    expect(entries).toHaveLength(2)
    expect(entries.map((entry) => entry.attributes('data-stack-recovery-operation'))).toEqual([incomplete.id, recoverable.id])
    expect(entries[0].text()).toContain(STACK_OPERATION_STATE_LABELS.running)
    expect(entries[1].text()).toContain(STACK_OPERATION_STATE_LABELS.planned)
    const recoveries = wrapper.get('[data-ui="stacks.recoveries"]').text()
    expect(recoveries).toContain(STACK_COPY.recoveryIncompleteHeading)
    expect(recoveries).toContain(STACK_COPY.recoveryRecoverableHeading)
    expect(mutatingCalls()).toBe(0)

    await entries[0].trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-stack-abort]').exists()).toBe(true)
    await wrapper.get('[data-stack-abort]').trigger('click')
    await flushPromises()
    expect(mockCommands.abortStackRestack).toHaveBeenCalledTimes(1)
  })

  it('names the foreign tool a stack was imported from', async () => {
    const imported = diamondStackFixture({
      provenance: { kind: 'imported', record: { snapshot: graphiteSnapshotFixture(), importedAtUnixMs: 1_788_512_400_000 } },
    })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([imported]))

    const { wrapper } = panel()
    await flushPromises()

    expect(wrapper.get('[data-stack-provenance-badge]').text())
      .toContain(STACK_COPY.provenanceImported(FOREIGN_STACK_TOOL_LABELS.graphite))
  })

  it('surfaces a stack load failure instead of an empty stack list', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue({
      status: 'error' as const,
      error: { code: 'ipc' as const, message: 'repository is locked' } as IpcError,
    })

    const { wrapper, messages } = panel()
    const messageCount = messages.items.length
    await flushPromises()

    const failureEntry = messages.items.at(-1)
    expect(messages.items).toHaveLength(messageCount + 1)
    expect(failureEntry?.severity).toBe('error')
    expect(failureEntry?.text).toContain('repository is locked')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('repository is locked')
    expect(wrapper.text()).not.toContain(failureEntry?.text)
    expect(wrapper.find('[data-stack-empty]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-build-preview]').exists()).toBe(false)
  })

  it('submits the membership selection the user changed, not the previewed default', async () => {
    const preview = graphiteImportPreviewFixture()
    expect(preview.membershipChoices.length).toBeGreaterThan(0)
    expect(preview.membershipChoices.every((choice) => choice.keep === 'imported')).toBe(true)
    mockCommands.confirmStackImport.mockResolvedValue(ok(stackImportOutcomeFixture(preview)))

    const { wrapper } = await importPreviewPanel(preview)
    const imported = preview.stacks.map((stack) => ({
      ...stack,
      provenance: { kind: 'imported' as const, record: stackImportOutcomeFixture(preview).record },
    }))
    expect(imported.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing(imported))

    const options = wrapper.findAll('[data-stack-import-membership-option]')
    expect(options).toHaveLength(preview.membershipChoices.length * STACK_MEMBERSHIP_KEEP_OPTIONS.length)
    expect(mutatingCalls()).toBe(0)

    for (const choice of preview.membershipChoices) {
      await wrapper.get(`[data-stack-import-membership-option="${choice.branchName}:existing"]`).trigger('click')
    }
    await wrapper.get('[data-ui="stacks.import.confirm"]').trigger('click')
    await flushPromises()

    expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
    expect(wrapper.get('.sp-main-content').isVisible()).toBe(true)
    expect(preview.bindingHints.length).toBeGreaterThan(0)
    expect(useMessagesStore().items.filter(message => message.key.startsWith('stack-import-verification:'))).toHaveLength(1)
    expect(useMessagesStore().items.some(item => item.text === 'No pull request matched the imported branch and commit.')).toBe(true)
    const submitted = mockCommands.confirmStackImport.mock.calls[0]
    expect(submitted[0]).toBe(repoPath)
    expect(submitted[1]).toBe(GRAPHITE_TOOL)
    expect(submitted[2]).toEqual(preview)
    expect(submitted[3]).toEqual(preview.membershipChoices.map((choice) => ({ ...choice, keep: 'existing' })))
  })

  it('shows unsupported remote verification after importing the stack', async () => {
    const preview = graphiteImportPreviewFixture()
    const outcome = stackImportOutcomeFixture(preview)
    outcome.verificationIssues = preview.bindingHints.map((hint) => ({ hint, reason: 'unsupportedRemote' }))
    mockCommands.confirmStackImport.mockResolvedValue(ok(outcome))

    const { wrapper } = await importPreviewPanel(preview)
    mockCommands.listStacksForRepository.mockResolvedValue(listing(preview.stacks.map((stack) => ({
      ...stack, provenance: { kind: 'imported' as const, record: outcome.record },
    }))))
    await wrapper.get('[data-ui="stacks.import.confirm"]').trigger('click')
    await flushPromises()

    expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.some(item => item.text === STACK_IMPORT_VERIFICATION_REASON_LABELS.unsupportedRemote)).toBe(true)
  })

  it('publishes the typed import refusal to the message centre when membership no longer matches the preview', async () => {
    const preview = graphiteImportPreviewFixture()
    expect(preview.membershipChoices.length).toBeGreaterThan(0)
    mockCommands.confirmStackImport.mockResolvedValue({
      status: 'error' as const,
      error: {
        code: 'stack' as const,
        message: RAW_IPC_MESSAGE,
        refusal: { kind: 'stack' as const, reason: 'foreignMembershipChoiceUnoffered' as const },
      } as IpcError,
    })

    const { wrapper } = await importPreviewPanel(preview)
    const messageCount = useMessagesStore().items.length
    await wrapper.get('[data-ui="stacks.import.confirm"]').trigger('click')
    await flushPromises()

    expect(mockCommands.confirmStackImport).toHaveBeenCalledTimes(1)
    const refusalEntry = useMessagesStore().items.at(-1)
    const refusalText = refusalEntry?.text ?? ''
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(refusalEntry?.key).toBe(`stack:${repoPath}:import`)
    expect(refusalEntry?.identity).toEqual({ kind: 'stack-import', subject: JSON.stringify([repoPath, GRAPHITE_TOOL]) })
    expect(refusalEntry?.severity).toBe('error')
    expect(refusalText).toContain(STACK_REFUSAL_COPY.foreignMembershipChoiceUnoffered)
    expect(refusalText).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(refusalText)
    expect(preview.unimportable.length).toBeGreaterThan(0)
    expect(useMessagesStore().items.filter(item => item.source === STACK_COPY.importPreviewHeading).map(item => item.key).sort())
      .toEqual([
        ...preview.unimportable.map(item => `stack-import:${repoPath}:${GRAPHITE_TOOL}:${item.branchName}:${item.parentBranch ?? ''}`),
        `stack:${repoPath}:import`,
      ].sort())
    expect(wrapper.find('[data-ui="stacks.import-handoff"]').exists()).toBe(false)
    expect(wrapper.get('.sp-main-content').isVisible()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(true)
    const options = wrapper.findAll('[data-stack-import-membership-option]')
    expect(options).toHaveLength(preview.membershipChoices.length * STACK_MEMBERSHIP_KEEP_OPTIONS.length)
  })

  it('renders the engine-derived join gate on the joining node only', async () => {
    const stack = diamondStackFixture()
    const joinBranches = stackJoinBranchNames(stack)
    expect(joinBranches.length).toBeGreaterThan(0)
    expect(joinBranches.length).toBeLessThan(stack.nodes.length)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.getStackNavigationView.mockResolvedValue(ok(navigationView(joinBranches[0], false)))

    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const rows = stackRows(wrapper)
    expect(rows).toHaveLength(stack.nodes.length)
    const gated = rows.filter((row) => row.find('[data-stack-join-gate]').exists())
    expect(gated).toHaveLength(joinBranches.length)
    expect(gated.map((row) => row.props('branchName'))).toEqual(joinBranches)
    expect(gated[0].get('[data-stack-join-gate]').attributes('data-stack-join-gate')).toBe('blocked')
    expect(mockCommands.getStackNavigationView).toHaveBeenCalledWith(repoPath, stack, joinBranches[0])
  })

  it('renders an open join gate distinguishably from a blocked one', async () => {
    const stack = diamondStackFixture()
    const joinBranches = stackJoinBranchNames(stack)
    expect(joinBranches.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.getStackNavigationView.mockResolvedValue(ok(navigationView(joinBranches[0], true)))

    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()

    const pill = wrapper.get('[data-stack-join-gate]')
    expect(pill.attributes('data-stack-join-gate')).toBe('open')
    expect(pill.text()).toBe(STACK_JOIN_GATE_LABELS.open)
    expect(wrapper.find('[data-stack-join-error]').exists()).toBe(false)
  })

  it('surfaces a refused join navigation read without dropping the node list', async () => {
    const stack = diamondStackFixture()
    const joinBranches = stackJoinBranchNames(stack)
    const boundBranches = stack.nodes.filter(node => node.providerBinding !== null).map(node => node.branchName)
    expect(joinBranches).toHaveLength(1)
    expect(boundBranches.length).toBeGreaterThan(0)
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.getStackNavigationView.mockResolvedValue(ipcFailure())

    const { wrapper, messages } = panel(liveTips([stack]))
    const messageCount = messages.items.length
    await flushPromises()

    const failureEntry = messages.items.find(item => item.key === `stack-join:${repoPath}:${joinBranches[0]}`)
    const expectedKeys = [
      ...boundBranches.map(branchName => `stack-branch-summary:${repoPath}:${stack.id}:${branchName}`),
      `stack-join:${repoPath}:${joinBranches[0]}`,
    ]
    expect(messages.items.slice(messageCount).map(item => item.key).sort()).toEqual(expectedKeys.sort())
    expect(failureEntry?.severity).toBe('error')
    expect(failureEntry?.text).toBe(STACK_COPY.joinNavigationFailed)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failureEntry?.text)
    expect(stackRows(wrapper)).toHaveLength(stack.nodes.length)
    expect(wrapper.find('[data-stack-join-gate]').exists()).toBe(false)
  })
})

describe('stack QA regressions', () => {
  it('NGG-909 exposes a skipped subtree and lets the user preview a retry', async () => {
    const skippedOperation = stackOperationFixture()
    const root = skippedOperation.steps.find((step) => step.branchName === 'feature/b')
    if (root === undefined) throw new Error('Missing skipped root fixture')
    root.state = 'skipped'
    root.resolution = null
    if (root.action.kind !== 'refUpdate') throw new Error('Missing ref update')
    root.action.newOid = root.action.expectedOid
    skippedOperation.steps = skippedOperation.steps.filter((step) => step.branchName !== 'feature/join')
    const paused = pausedStackOperationFixture([stackPause('feature/b', { blockedDescendants: ['feature/join', 'feature/d'] })])
    const { wrapper } = await appliedRestack(paused)
    mockCommands.skipStackRestackNode.mockResolvedValue(ok(skippedOperation))
    await wrapper.get('[data-stack-skip]').trigger('click')
    await flushPromises()
    const rows = wrapper.findAll('[data-stack-skipped]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(3)
    expect(rows.map((row) => row.attributes('data-stack-skipped')))
      .toEqual(['feature/d', 'feature/join', 'feature/b'])
    expect(wrapper.get('[data-stack-operation-state="completed"]').text())
      .toContain('feature/b and 2 descendants')
    expect(wrapper.get('[data-stack-operation-state="completed"]').classes()).not.toContain('bg-passed')
    expect(wrapper.get('[data-stack-build-preview]').text()).toBe(STACK_COPY.retrySkipped)
    mockCommands.previewStackRestack.mockClear()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    expect(mockCommands.previewStackRestack).toHaveBeenCalledTimes(1)
  })

  it('NGG-936 clears undone skipped history and retains it when Undo fails', async () => {
    const operation = stackOperationFixture()
    const skipped = operation.steps.find((step) => step.branchName === 'feature/b')
    if (skipped === undefined || skipped.action.kind !== 'refUpdate') throw new Error('Missing skipped ref update')
    skipped.state = 'skipped'
    skipped.resolution = null
    skipped.action.newOid = skipped.action.expectedOid
    const { wrapper, store } = await appliedRestack(operation)
    expect(wrapper.get('[data-stack-operation-state="completed"]').text()).toContain('feature/b')
    expect(wrapper.find('[data-stack-operation-history]').exists()).toBe(true)
    mockCommands.restoreStackBackup.mockResolvedValueOnce(ipcFailure())
    const messageCount = useMessagesStore().items.length
    await wrapper.get('[data-stack-undo]').trigger('click')
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()
    const failureEntry = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(failureEntry?.severity).toBe('error')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(failureEntry?.text)
    expect(wrapper.find('[data-stack-operation-history]').exists()).toBe(true)
    expect(wrapper.get('[data-stack-operation-state="completed"]').text()).toContain('feature/b')

    mockCommands.restoreStackBackup.mockResolvedValue(ok(stackBackupRestoreFixture(operation.id, MOVED_UNDO_BRANCHES)))
    expect(wrapper.find('[data-ui="stacks.undo.body"]').exists()).toBe(true)
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.text).toBe(STACK_COPY.undoRestored(MOVED_UNDO_BRANCHES.length))
    expect(wrapper.find('[data-stack-operation-history]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-operation-state]').exists()).toBe(false)

    store.selectStack(repoPath, null)
    store.selectStack(repoPath, operation.stackId)
    await flushPromises()
    expect(wrapper.find('[data-stack-operation-history]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-operation-state]').exists()).toBe(false)
  })

  it('NGG-925 preserves skipped badges and scopes outcomes and Undo to the selected stack', async () => {
    const operation = stackOperationFixture()
    const root = operation.steps.find((step) => step.branchName === 'feature/b')
    if (root === undefined) throw new Error('Missing skipped root fixture')
    root.state = 'skipped'
    root.resolution = null
    if (root.action.kind !== 'refUpdate') throw new Error('Missing ref update')
    root.action.newOid = root.action.expectedOid
    const { wrapper, store } = await appliedRestack(operation)
    const first = diamondStackFixture()
    const second = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([first, second]))
    await store.load(repoPath)
    expect(store.stateFor(repoPath).stacks).toHaveLength(2)
    const before = wrapper.findAll('[data-stack-skipped]').map((row) => row.attributes('data-stack-skipped'))
    expect(before.length).toBeGreaterThan(0)
    store.selectStack(repoPath, second.id)
    await flushPromises()
    expect(wrapper.find('[data-stack-operation-state]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(false)
    const clean = stackOperationFixture({ id: FOREIGN_OPERATION_ID, stackId: second.id })
    mockCommands.applyStackRestack.mockResolvedValue(ok(clean))
    expect(await store.applyRestack(repoPath, second, diamondPreviewAllVerdicts())).toBe(true)
    await flushPromises()
    expect(wrapper.get('[data-stack-operation-state="completed"]').text()).toBe(STACK_OPERATION_STATE_LABELS.completed)
    store.selectStack(repoPath, first.id)
    await flushPromises()
    expect(wrapper.findAll('[data-stack-skipped]').map((row) => row.attributes('data-stack-skipped'))).toEqual(before)
    expect(wrapper.get('[data-stack-operation-state="completed"]').text()).toContain('feature/b')
    await wrapper.get('[data-stack-undo]').trigger('click')
    mockCommands.restoreStackBackup.mockResolvedValue(ok(stackBackupRestoreFixture(operation.id, ['feature/b'])))
    await wrapper.get('[data-ui="stacks.undo.confirm"]').trigger('click')
    await flushPromises()
    expect(mockCommands.restoreStackBackup.mock.calls[0]?.[1]).toBe(operation.id)
  })

  it.each([false, true])('NGG-909 excludes replayed descendants after skip (carried owner: %s)', async (carriedOwner) => {
    mockCommands.reconcileStack.mockResolvedValue(ipcFailure())
    const operation = stackOperationFixture()
    expect(operation.steps.length).toBeGreaterThan(0)
    const root = operation.steps.find((step) => step.branchName === 'feature/b')
    if (root === undefined || root.action.kind !== 'refUpdate') throw new Error('Missing root ref update')
    const skipped = {
      ...root, ordinal: operation.steps.length, state: 'skipped' as const, resolution: null,
      action: { ...root.action, newOid: root.action.expectedOid },
    }
    if (carriedOwner) {
      operation.steps.push(skipped, {
        ...root, ordinal: skipped.ordinal + 1, resolution: null,
        action: { ...root.action, expectedOid: root.action.newOid, newOid: root.action.expectedOid },
      })
    } else {
      operation.steps = operation.steps.filter((step) => step !== root)
      operation.steps.push(skipped)
    }
    const paused = pausedStackOperationFixture([stackPause('feature/b', { blockedDescendants: ['feature/join', 'feature/d'] })])
    const { wrapper, store } = await appliedRestack(paused)
    await store.reconcile(repoPath, diamondStackFixture())
    await flushPromises()
    expect(store.stateFor(repoPath).reconciliationErrors[diamondStackFixture().id]?.message).toBe(RAW_IPC_MESSAGE)
    mockCommands.skipStackRestackNode.mockResolvedValue(ok(operation))
    await wrapper.get('[data-stack-skip]').trigger('click')
    await flushPromises()

    const rows = stackRows(wrapper)
    expect(rows.length).toBe(diamondStackFixture().nodes.length)
    expect(rows.length).toBeGreaterThan(0)
    expect(wrapper.find('[data-stack-row-error]').exists()).toBe(false)
    for (const row of rows) expect(row.props('verdict')).toBeNull()
    expect(wrapper.findAll('[data-stack-skipped]').map((row) => row.attributes('data-stack-skipped')))
      .toEqual(['feature/b'])
    const replayed = rows.find((row) => row.props('branchName') === 'feature/join')
    if (replayed === undefined) throw new Error('Missing replayed descendant row')
    expect(replayed.get('[data-stack-current-state]').text()).toBe(STACK_COPY.nodeNotChecked)
    expect(replayed.find('[data-stack-resolution-tier]').exists()).toBe(false)
    const historyRows = stackHistoryRows(wrapper)
    expect(historyRows).toHaveLength(rows.length)
    const replayedHistory = historyRows.find((row) => row.props('branchName') === 'feature/join')
    if (replayedHistory === undefined) throw new Error('Missing replayed descendant history row')
    expect(replayedHistory.props('resolutionTier')).toBe('structural')
    expect(wrapper.get('[data-stack-operation-state="completed"]').text())
      .toBe(STACK_COPY.completedWithSkipped('feature/b', 0))
    expect(wrapper.get('[data-stack-build-preview]').text()).toBe(STACK_COPY.retrySkipped)
  })

  it('NGG-2008 identifies a disappeared stack by its saved branch instead of its opaque ID', async () => {
    const operation = stackOperationFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([{
      operationId: operation.id, stackId: operation.stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }],
      writtenAtUnixMs: operation.updatedAtUnixMs, status: { kind: 'restorable' },
    }]))
    const { wrapper, store } = panel()
    await flushPromises()
    store.rememberOperations(repoPath, [operation])
    await flushPromises()
    const title = wrapper.get('[data-stack-restore-title]')
    expect(title.text()).toBe(`${STACK_COPY.restorePointOperation} · ${STACK_COPY.restorePointMissingStack('feature/b')}`)
    expect(wrapper.get('[data-stack-restore-point]').text()).toContain(STACK_COPY.nodeCount(1))
    await wrapper.get('[data-stack-restore-point] .sp-restore-disclosure').trigger('click')
    expect(wrapper.get('[data-stack-restore-point] .sp-restore-branches').text()).toContain('feature/b')
    expect(title.text()).not.toContain(operation.id)
    expect(title.text()).not.toContain(operation.stackId)
    expect(title.attributes('title')).not.toContain(operation.stackId)
    expect(title.attributes('title')).toContain(operation.id)
    await wrapper.get(`[data-stack-timeline-operation="${operation.id}"] .sp-timeline-entry`).trigger('click')
    expect(wrapper.get('.sp-operation-branches').text()).toContain(STACK_COPY.restorePointMissingStack('feature/b'))
  })

  it('NGG-913 shows every import branch, parent and linked request before confirmation', async () => {
    const stack = diamondStackFixture()
    const preview = graphiteImportPreviewFixture({ stacks: [stack] })
    const { wrapper } = await importPreviewPanel(preview)
    const tree = wrapper.get(`[data-stack-import-tree="${stack.id}"]`)
    expect(stack.nodes.length).toBeGreaterThan(0)
    expect(stack.edges.length).toBeGreaterThan(stack.nodes.length)
    expect(tree.findAll('[data-stack-import-node]')).toHaveLength(stack.nodes.length)
    expect(tree.findAll('[data-stack-import-parent]')).toHaveLength(stack.edges.length)
    expect(tree.text()).toContain('Trunk: main')
    for (const edge of stack.edges) {
      expect(tree.get(`[data-stack-import-node="${edge.childBranch}"]`).text())
        .toContain(STACK_COPY.importParent(edge.parentBranch, edge.primary))
    }
    const bound = stack.nodes.filter((node) => node.providerBinding !== null)
    expect(bound.length).toBeGreaterThan(0)
    for (const node of bound) {
      if (node.providerBinding === null) throw new Error('Missing binding')
      expect(tree.get(`[data-stack-import-node="${node.branchName}"]`).text())
        .toContain(STACK_COPY.importPreviewBindingHint(node.branchName, node.providerBinding.changeRequestNumber))
    }
    expect(tree.get('[data-stack-import-node="feature/a"]').text()).toContain('101')
    expect(mockCommands.confirmStackImport).not.toHaveBeenCalled()
  })

  it('NGG-933 places primary children above parents and names every parent', async () => {
    const stack = diamondStackFixture({
      nodes: ['t/a', 't/b1', 't/b2', 't/c'].map((name) => stackNode(name, NODE_A_SHA)),
      edges: [stackEdge('t/a', 'main', TRUNK_SHA), stackEdge('t/b1', 't/a', NODE_A_SHA),
        stackEdge('t/b2', 't/a', NODE_A_SHA), stackEdge('t/c', 't/b1', NODE_A_SHA)],
    })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper } = panel()
    await flushPromises()
    const rows = stackRows(wrapper)
    expect(rows).toHaveLength(4)
    expect(rows.map((row) => row.props('branchName'))).toEqual(['t/c', 't/b1', 't/b2', 't/a'])
    expect(rows.map((row) => row.attributes('data-stack-depth'))).toEqual(['2', '1', '1', '0'])
    expect(rows.map((row) => row.get('[data-stack-parent]').text())).toEqual(
      ['t/b1', 't/a', 't/a', 'main'].map(STACK_COPY.parentBranches),
    )
  })

  it('NGG-907 keeps a diamond join and its descendants under the primary parent', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper } = panel()
    await flushPromises()
    const rows = stackRows(wrapper)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(stack.nodes.length)
    expect(rows.map((row) => row.props('branchName'))).toEqual([
      'feature/d', 'feature/join', 'feature/b', 'feature/c', 'feature/a',
    ])
    expect(rows.map((row) => row.attributes('data-stack-depth'))).toEqual(['3', '2', '1', '1', '0'])
    expect(rows.map((row) => row.get('[data-stack-parent]').text())).toEqual([
      'feature/join', 'feature/b, feature/c', 'feature/a', 'feature/a', 'main',
    ].map(STACK_COPY.parentBranches))
  })

  it('NGG-908 distinguishes stacks on the same trunk by root branch', async () => {
    const stacks = ['first/root', 'second/root'].map((branchName) => diamondStackFixture({
      id: branchName,
      nodes: [stackNode(branchName, NODE_A_SHA)],
      edges: [stackEdge(branchName, 'main', TRUNK_SHA)],
    }))
    mockCommands.listStacksForRepository.mockResolvedValue(listing(stacks))
    const { wrapper } = panel()
    await flushPromises()
    const buttons = wrapper.findAll('[data-stack-id]')
    expect(buttons).toHaveLength(2)
    expect(buttons[0].text()).toContain('first/root')
    expect(buttons[1].text()).toContain('second/root')
    for (const button of buttons) expect(button.get('[data-stack-trunk]').text()).toBe(STACK_VIEW_COPY.trunkCard('main'))
  })

  it('NGG-911 clears skipped-branch verdicts and rejects a preview started before the mutation', async () => {
    mockCommands.reconcileStack.mockResolvedValue(ipcFailure())
    const operation = pausedStackOperationFixture([stackPause('feature/c')])
    const { wrapper, store } = await appliedRestack(operation)
    const stack = diamondStackFixture()
    await store.reconcile(repoPath, stack)
    await flushPromises()
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.message).toBe(RAW_IPC_MESSAGE)
    const preview = diamondPreviewAllVerdicts()
    let resolvePreview!: (value: { status: 'ok'; data: typeof preview }) => void
    mockCommands.previewStackRestack.mockImplementationOnce(() => new Promise((resolve) => { resolvePreview = resolve }))
    const pending = store.previewRestack(repoPath, stack)
    mockCommands.skipStackRestackNode.mockResolvedValue(ok(stackOperationFixture()))
    expect(await store.skipNode(repoPath, operation.id, 'feature/c')).toBe(true)
    resolvePreview(ok(preview))
    expect(await pending).toBe(false)
    await flushPromises()
    const rows = stackRows(wrapper)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(stack.nodes.length)
    expect(wrapper.find('[data-stack-row-error]').exists()).toBe(false)
    for (const row of rows) {
      expect(row.props('verdict')).toBeNull()
      expect(row.get('[data-stack-current-state]').text()).toBe(STACK_COPY.nodeNotChecked)
      expect(row.find('[data-stack-resolution-tier]').exists()).toBe(false)
    }
    expect(store.stateFor(repoPath).preview).toBeNull()
  })

  it.each(['completed', 'aborted', 'paused'] as const)(
    'NGG-911 does not invent unchanged verdicts from a %s operation journal', async (kind) => {
      mockCommands.reconcileStack.mockResolvedValue(ipcFailure())
      const { wrapper, store, operation } = await appliedRestack(stackOperationFixture({ state: operationState(kind) }))
      const stack = diamondStackFixture()
      await store.reconcile(repoPath, stack)
      await flushPromises()
      expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.message).toBe(RAW_IPC_MESSAGE)
      const rows = stackRows(wrapper)
      expect(rows.length).toBeGreaterThan(0)
      expect(rows).toHaveLength(diamondStackFixture().nodes.length)
      expect(useMessagesStore().items.some(item => item.text === RAW_IPC_MESSAGE)).toBe(true)
      for (const row of rows) {
        expect(row.props('verdict')).toBeNull()
        expect(row.get('[data-stack-current-state]').text()).toBe(kind === 'paused' && row.props('branchName') === 'feature/c' ? STACK_OUTCOME_LABELS.conflicted : STACK_COPY.nodeNotChecked)
        expect(row.find('[data-stack-resolution-tier]').exists()).toBe(false)
      }
      store.repoState(repoPath).restore = stackBackupRestoreFixture(operation.id, ['feature/b'])
      await flushPromises()
      expect(stackRows(wrapper)).toHaveLength(rows.length)
      for (const row of stackRows(wrapper)) {
        expect(row.props('verdict')).toBeNull()
        expect(row.get('[data-stack-current-state]').text()).toBe(kind === 'paused' && row.props('branchName') === 'feature/c' ? STACK_OUTCOME_LABELS.conflicted : STACK_COPY.nodeNotChecked)
        expect(row.find('[data-stack-resolution-tier]').exists()).toBe(false)
      }
    },
  )
  it('NGG-1766 previews three restore points with accessible disclosures', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const points = Array.from({ length: 6 }, (_, index) => ({
      operationId: `restore-${index}`, stackId: stack.id,
      branches: [{ branchName: 'feature/a', targetOid: NODE_A_SHA }],
      writtenAtUnixMs: index, status: { kind: 'restorable' },
    }))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok(points))
    const { wrapper } = panel()
    await flushPromises()
    const rows = wrapper.findAll('[data-stack-restore-point]')
    expect(rows).toHaveLength(STACK_RESTORE_POINT_PREVIEW_LIMIT)
    expect(rows.map((row) => row.attributes('data-stack-restore-point'))).toEqual([...points].reverse().slice(0, STACK_RESTORE_POINT_PREVIEW_LIMIT).map((point) => point.operationId))
    for (const row of rows) {
      expect(row.get('.sp-restore-disclosure').attributes('aria-expanded')).toBe('false')
      expect(row.find('.sp-restore-branches').exists()).toBe(false)
    }
    const showAll = wrapper.get('.sp-restore-show-all')
    expect(showAll.text()).toBe(STACK_VIEW_COPY.showAllRestorePoints(points.length))
    await showAll.trigger('click')
    expect(showAll.attributes('aria-expanded')).toBe('true')
    expect(wrapper.findAll('[data-stack-restore-point]')).toHaveLength(points.length)
    await showAll.trigger('click')
    expect(wrapper.findAll('[data-stack-restore-point]')).toHaveLength(STACK_RESTORE_POINT_PREVIEW_LIMIT)
    expect(wrapper.find('.sp-main [data-branch="main"]').exists()).toBe(true)
    expect(wrapper.find('.sp-inspector [data-stack-restore-points]').exists()).toBe(true)
    expect(wrapper.get('[data-stack-restore-points]').classes()).toContain('sp-restore-points')
  })

  it('NGG-1663 states that there are no restore points instead of an empty heading', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([]))
    const { wrapper } = panel()
    await flushPromises()
    expect(wrapper.get('[data-stack-restore-points]').text()).toContain(STACK_COPY.restorePointsEmpty)
    expect(wrapper.get('[data-stack-restore-points-empty]').classes()).toContain('gc-empty-state--inline')
    expect(STACK_COPY.restorePointsEmpty).toBe('No restore points yet.')
    expect(wrapper.findAll('[data-stack-restore-point]')).toHaveLength(0)
  })

  it('NGG-1663 tracks restore point loading as one background task and renders nothing inline', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    let resolveRead!: (value: ReturnType<typeof ok>) => void
    mockCommands.listStackRestorePoints.mockImplementation(() => new Promise((resolve) => { resolveRead = resolve }))
    const { wrapper, store, tasks } = panel()
    await flushPromises()
    expect(store.repoState(repoPath).restorePointLoadState).toBe('loading')
    expect(tasks.tasks.filter(task => task.subject === STACK_COPY.restorePointsLoading)).toHaveLength(1)
    expect(wrapper.find('[data-stack-restore-points-loading]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-restore-points]').text()).not.toContain(STACK_COPY.restorePointsLoading)
    expect(wrapper.get('[data-stack-restore-points]').text()).not.toContain(STACK_COPY.restorePointsEmpty)
    resolveRead(ok([]))
    await flushPromises()
    expect(tasks.tasks.filter(task => task.subject === STACK_COPY.restorePointsLoading)).toHaveLength(0)
    expect(wrapper.get('[data-stack-restore-points]').text()).toContain(STACK_COPY.restorePointsEmpty)
  })

  it('NGG-1841 publishes restore point load failures with their IPC code', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    mockCommands.listStackRestorePoints.mockResolvedValueOnce({
      status: 'error', error: { code: 'worktree_not_a_working_tree', message: 'restore point read failed' },
    })
    const { store, tasks } = panel()
    await flushPromises()

    expect(store.repoState(repoPath).restorePointLoadState).toBe('error')
    expect(tasks.failures.filter(failure => failure.subject === STACK_COPY.restorePointsLoading)).toHaveLength(0)
    const failures = useMessagesStore().items.filter(item => item.text === 'restore point read failed')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it('NGG-1663 shows no restore point note while the load has not started', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    mockCommands.listStackRestorePoints.mockResolvedValue(ok([]))
    const { wrapper, store, tasks } = panel()
    await flushPromises()
    store.repoState(repoPath).restorePointLoadState = 'idle'
    await flushPromises()
    expect(wrapper.find('[data-stack-restore-points-empty]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-restore-points-loading]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-restore-points]').text()).toBe(STACK_COPY.restorePointsHeading)
    expect(tasks.tasks.filter(task => task.subject === STACK_COPY.restorePointsLoading)).toHaveLength(0)
  })

  it('NGG-933 walks branch details in primary parent order', async () => {
    mockCommands.listStacksForRepository.mockResolvedValue(listing([diamondStackFixture()]))
    const { wrapper } = panel()
    await flushPromises()
    expect(wrapper.get('[data-stack-selected-detail]').text()).toContain('feature/a')
    expect(wrapper.get('[data-stack-walk-prev]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-stack-walk-next]').trigger('click')
    expect(wrapper.get('[data-stack-selected-detail]').text()).toContain(STACK_VIEW_COPY.walk(2, diamondStackFixture().nodes.length))
    await wrapper.get('[data-stack-walk-prev]').trigger('click')
    expect(wrapper.get('[data-stack-selected-detail]').text()).toContain(STACK_VIEW_COPY.walk(1, diamondStackFixture().nodes.length))
  })

  it('NGG-933 exposes pause context and opens its conflict resolver on demand', async () => {
    const pause = stackPause('feature/c', { blockedDescendants: ['feature/join'] })
    const { wrapper } = await appliedRestack(pausedStackOperationFixture([pause]))
    const context = wrapper.get('[data-stack-pause-details]')
    expect(context.text()).toContain(pause.worktreePath)
    expect(context.text()).toContain(pause.conflictedPaths[0])
    expect(context.text()).toContain(pause.blockedDescendants[0])
    expect(wrapper.find('gc-conflict-resolution-panel-stub').exists()).toBe(false)
    await wrapper.get('[data-stack-open-resolver]').trigger('click')
    expect(wrapper.getComponent(GcConflictResolutionPanel).props('repoPath')).toBe(pause.worktreePath)
    expect(wrapper.get('[data-stack-open-resolver]').attributes('aria-expanded')).toBe('true')
    await wrapper.get('[data-stack-open-resolver]').trigger('click')
    expect(wrapper.findComponent(GcConflictResolutionPanel).exists()).toBe(false)
  })

  it('NGG-933 switches preview modes without showing competing apply actions', async () => {
    const stack = diamondStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(diamondPreviewAllVerdicts()))
    mockCommands.previewStackSubmission.mockResolvedValue(ok(submissionPreviewFixture(stack)))
    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(true)
    await wrapper.get('[data-stack-submission-preview-open]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="stacks.submission.confirm"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(false)
    await wrapper.get('[data-stack-build-preview]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.submission.confirm"]').exists()).toBe(false)
    await wrapper.get('[data-ui="stacks.restack.cancel"]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.restack.confirm"]').exists()).toBe(false)
  })

  it('shows branch commits, parent counts, change size, and cached PR facts in its row', async () => {
    const stack = linearStackFixture({ nodes: [stackNode('feature/a', NODE_A_SHA, { providerBinding: providerBinding(17, 'main') })] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA, baseOid: TRUNK_SHA, tipOid: NODE_A_SHA,
      ahead: 2, behind: 1, filesChanged: 3, additions: 10, deletions: 4,
      commits: [{ oid: NODE_A_SHA, subject: 'Show branch details' }], commitsTruncated: false,
      checkedOut: true, canAdoptTip: false,
      pullRequest: { state: 'open', ciStatus: 'passed', reviewDecision: 'approved', stale: false }, unavailable: null,
    } satisfies StackBranchSummary]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()
    const row = wrapper.get('[data-stack-row-details="feature/a"]')
    expect(row.get('[data-stack-ahead-behind]').text()).toContain('2 ahead')
    expect(row.get('[data-stack-change-size]').text()).toContain('3 files')
    expect(row.get('[data-stack-pr-ci]').text()).toContain('passed')
    expect(row.get('[data-stack-pr-review]').text()).toContain('approved')
    expect(row.text()).toContain(STACK_ROW_COPY.checkedOut)
    await row.get('[data-stack-toggle-commits]').trigger('click')
    expect(row.get('[data-stack-commits]').text()).toContain('Show branch details')
    expect(wrapper.get('[data-stack-summary]').text()).toContain('1 in sync')
  })

  it('explains parent movement and previews restack from the affected branch', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.reconcileStack.mockResolvedValue(ok([{ branchName: 'feature/a', outcome: { kind: 'parentMoved', movedParents: ['main'] } }]))
    mockCommands.previewStackRestack.mockResolvedValue(ok(stackPreviewFixture(stack.id, [stackNodePreview('feature/a', 'unchanged')])))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()
    expect(useMessagesStore().items.some(item => item.text === STACK_ROW_COPY.parentMoved)).toBe(true)
    await wrapper.get('[data-stack-restack="feature/a"]').trigger('click')
    expect(mockCommands.previewStackRestack).toHaveBeenCalledWith(repoPath, stack, 'feature/a')
  })

  it('reviews an upstream merge from the affected branch', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.reconcileStack.mockResolvedValue(ok([{
      branchName: 'feature/a', outcome: { kind: 'parentMerged', mergedParents: [] },
    }]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()
    const scan = vi.spyOn(store, 'checkUpstreamMerges').mockResolvedValue()
    expect(useMessagesStore().items.some(item => item.text === STACK_ROW_COPY.parentMerged)).toBe(true)
    await wrapper.get('[data-stack-review-merge="feature/a"]').trigger('click')
    expect(scan).toHaveBeenCalledWith(repoPath, expect.any(Map))
  })

  it('adopts only a fast-forwarded external tip through update_stack', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.reconcileStack.mockResolvedValue(ok([{ branchName: 'feature/a', outcome: { kind: 'tipMovedExternally' } }]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA, baseOid: TRUNK_SHA, tipOid: NODE_B_SHA,
      ahead: 2, behind: 0, filesChanged: 1, additions: 2, deletions: 0,
      commits: [], commitsTruncated: false, checkedOut: false,
      canAdoptTip: true, pullRequest: null, unavailable: null,
    } satisfies StackBranchSummary]))
    const { wrapper, store } = panel(liveTips([stack], { 'feature/a': NODE_B_SHA }))
    await flushPromises()
    vi.spyOn(store, 'afterMutation').mockResolvedValue()
    vi.spyOn(store, 'reload').mockResolvedValue()
    await wrapper.get('[data-stack-adopt="feature/a"]').trigger('click')
    await flushPromises()
    expect(mockCommands.updateStack).toHaveBeenCalledTimes(1)
    expect(mockCommands.updateStack).toHaveBeenCalledWith(repoPath, expect.any(Object), null)
    expect(mockCommands.updateStack.mock.calls[0]?.[1].nodes[0].tipOid).toBe(NODE_B_SHA)
  })

  it('guides rewritten tips without offering adoption', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.reconcileStack.mockResolvedValue(ok([{ branchName: 'feature/a', outcome: { kind: 'tipMovedExternally' } }]))
    const { wrapper } = panel(liveTips([stack], { 'feature/a': NODE_B_SHA }))
    await flushPromises()
    expect(useMessagesStore().items.some(item => item.text === STACK_ROW_COPY.tipMovedExternally)).toBe(true)
    expect(wrapper.find('[data-stack-adopt]').exists()).toBe(false)
  })

  it('keeps branch read failures and action failures in the affected row', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA, baseOid: null, tipOid: null,
      ahead: 0, behind: 0, filesChanged: 0, additions: 0, deletions: 0,
      commits: [], commitsTruncated: false, checkedOut: false,
      canAdoptTip: false, pullRequest: null, unavailable: 'missingBranch',
    } satisfies StackBranchSummary]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()
    expect(wrapper.find('[data-stack-row-partial]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'Branch is missing. Refresh the stack.')).toBe(true)
    expect(wrapper.find('[data-stack-reconciliation-error]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-row-details="feature/a"]').text()).not.toContain(STACK_ROW_COPY.unavailable)
    expect(wrapper.find('[data-stack-ahead-behind]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-change-size]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-history="feature/a"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-stack-diff="feature/a"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-stack-toggle-commits="feature/a"]').attributes('disabled')).toBeDefined()
  })

  it('opens history and branch diff from its merge base', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: NODE_B_SHA, baseOid: TRUNK_SHA,
      tipOid: NODE_A_SHA, ahead: 1, behind: 1, filesChanged: 1, additions: 1, deletions: 0,
      commits: [], commitsTruncated: false, checkedOut: false, canAdoptTip: false,
      pullRequest: null, unavailable: null,
    } satisfies StackBranchSummary]))
    const { wrapper } = panel(liveTips([stack]))
    await flushPromises()
    await wrapper.get('[data-stack-history="feature/a"]').trigger('click')
    await wrapper.get('[data-stack-diff="feature/a"]').trigger('click')
    expect(wrapper.emitted('openHistory')?.[0]).toEqual([NODE_A_SHA])
    expect(wrapper.emitted('openDiff')?.[0]).toEqual([TRUNK_SHA, NODE_A_SHA])
  })

  it('routes checkout and copy actions from the selected row', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, repository } = panel(liveTips([stack]))
    await flushPromises()
    const checkout = vi.spyOn(repository, 'checkoutBranch').mockResolvedValue(true)
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
    const readsBeforeCheckout = mockCommands.readStackBranchSummaries.mock.calls.length
    await wrapper.get('[data-stack-checkout="feature/a"]').trigger('click')
    await wrapper.get('[data-stack-copy="feature/a"]').trigger('click')
    await flushPromises()
    expect(checkout).toHaveBeenCalledWith(`${LOCAL_BRANCH_REF_PREFIX}feature/a`)
    expect(mockCommands.readStackBranchSummaries.mock.calls.length).toBeGreaterThan(readsBeforeCheckout)
    expect(writeText).toHaveBeenCalledWith('feature/a')
    expect(useMessagesStore().items.some(item => item.text === STACK_ROW_COPY.copyFailed)).toBe(false)
  })

  it('leaves checkout failure publication to the repository action', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, messages, repository } = panel(liveTips([stack]))
    repository.branches = repository.branches.map(branch => ({ ...branch, fullName: `${LOCAL_BRANCH_REF_PREFIX}${branch.name}` }))
    await flushPromises()
    mockCommands.checkoutBranch.mockResolvedValueOnce(ipcFailure())
    const messageCount = messages.items.length
    await wrapper.get('[data-stack-checkout="feature/a"]').trigger('click')
    await flushPromises()
    expect(mockCommands.checkoutBranch).toHaveBeenCalledOnce()
    expect(messages.items).toHaveLength(messageCount + 1)
    const failures = messages.items.filter(item => item.text === RAW_IPC_MESSAGE)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(RAW_IPC_MESSAGE)
    expect(wrapper.text()).not.toContain(STACK_ROW_COPY.checkoutFailed)
  })

  it('publishes one copy failure through the stack store', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, messages, tasks } = panel(liveTips([stack]))
    await flushPromises()
    const writeText = vi.fn().mockRejectedValue(new Error(STACK_ROW_COPY.copyFailed))
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
    const messageCount = messages.items.length
    await wrapper.get('[data-stack-copy="feature/a"]').trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenCalledWith('feature/a')
    expect(messages.items).toHaveLength(messageCount + 1)
    expect(messages.items.filter(item => item.text === STACK_ROW_COPY.copyFailed)).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
  })

  it('publishes one missing account failure through the stack store', async () => {
    const stack = linearStackFixture({ nodes: [stackNode('feature/a', NODE_A_SHA, { providerBinding: providerBinding(17, 'main') })] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, messages } = panel(liveTips([stack]))
    await flushPromises()
    const messageCount = messages.items.length
    await wrapper.get('[data-stack-open-pr="feature/a"]').trigger('click')
    await flushPromises()
    expect(mockCommands.openChangeRequestInBrowser).not.toHaveBeenCalled()
    expect(messages.items).toHaveLength(messageCount + 1)
    expect(messages.items.filter(item => item.text === STACK_ROW_COPY.prOpenFailed)).toHaveLength(1)
  })

  it('publishes one browser failure through the stack store', async () => {
    const stack = linearStackFixture({ nodes: [stackNode('feature/a', NODE_A_SHA, { providerBinding: providerBinding(17, 'main') })] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.openChangeRequestInBrowser.mockResolvedValue(ipcFailure())
    const { wrapper, messages, providers } = panel(liveTips([stack]))
    providers.accounts = [{
      connectionId: 'connected-account', kind: 'gitHub', deployment: 'cloud', accountId: 'remote-account',
      login: 'reviewer', apiOrigin: 'https://api.example.test', webOrigin: 'https://example.test',
      serverVersion: null, providerAccountId: 'account-1',
    } satisfies ProviderAccountView]
    await flushPromises()
    const messageCount = messages.items.length
    await wrapper.get('[data-stack-open-pr="feature/a"]').trigger('click')
    await flushPromises()
    expect(mockCommands.openChangeRequestInBrowser).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(messageCount + 1)
    expect(messages.items.filter(item => item.text === STACK_ROW_COPY.prOpenFailed)).toHaveLength(1)
  })

  it('opens the conflict resolver from the conflicted branch row', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    const { wrapper, store } = panel(liveTips([stack]))
    await flushPromises()
    store.stateFor(repoPath).operation = stackOperationFixture({ stackId: stack.id, state: { kind: 'paused', pauses: [stackPause('feature/a')] } })
    await flushPromises()
    await wrapper.get('[data-stack-resolve="feature/a"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-stack-open-resolver]').attributes('aria-expanded')).toBe('true')
  })

  it('opens a bound pull request through its matching provider account', async () => {
    const stack = linearStackFixture({ nodes: [stackNode('feature/a', NODE_A_SHA, { providerBinding: providerBinding(17, 'main') })] })
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.openChangeRequestInBrowser.mockResolvedValue(ok(null))
    const { wrapper, providers } = panel(liveTips([stack]))
    providers.accounts = [{
      connectionId: 'wrong-provider', kind: 'gitLab', deployment: 'cloud', accountId: 'remote-account',
      login: 'reviewer', apiOrigin: 'https://api.example.test', webOrigin: 'https://example.test',
      serverVersion: null, providerAccountId: 'account-1',
    } satisfies ProviderAccountView, {
      connectionId: 'connected-account', kind: 'gitHub', deployment: 'cloud', accountId: 'remote-account',
      login: 'reviewer', apiOrigin: 'https://api.example.test', webOrigin: 'https://example.test',
      serverVersion: null, providerAccountId: 'account-1',
    } satisfies ProviderAccountView]
    await flushPromises()
    await wrapper.get('[data-stack-open-pr="feature/a"]').trigger('click')
    await flushPromises()
    expect(mockCommands.openChangeRequestInBrowser).toHaveBeenCalledWith('connected-account', 'gitvane/ngg', 17)
  })

  it('tracks one branch detail task without inline loading and offers a retry on failure', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    let resolveRead!: (value: ReturnType<typeof ipcFailure>) => void
    mockCommands.readStackBranchSummaries.mockImplementation(() => new Promise((resolve) => { resolveRead = resolve }))
    const { wrapper, tasks, messages } = panel(liveTips([stack]))
    await flushPromises()
    expect(wrapper.find('[data-stack-row-loading]').exists()).toBe(false)
    expect(tasks.tasks.filter(task => task.subject === STACK_ROW_COPY.branchDetailsLoading)).toHaveLength(1)
    resolveRead(ipcFailure())
    await flushPromises()
    expect(tasks.tasks.filter(task => task.subject === STACK_ROW_COPY.branchDetailsLoading)).toHaveLength(0)
    expect(wrapper.find('[data-stack-row-load-error]').exists()).toBe(false)
    mockCommands.readStackBranchSummaries.mockResolvedValue(ok([{
      branchName: 'feature/a', parentBranch: 'main', parentTipOid: TRUNK_SHA, baseOid: TRUNK_SHA, tipOid: NODE_A_SHA,
      ahead: 1, behind: 0, filesChanged: 1, additions: 1, deletions: 0,
      commits: [], commitsTruncated: false, checkedOut: false, canAdoptTip: false,
      pullRequest: null, unavailable: null,
    } satisfies StackBranchSummary]))
    expect(wrapper.find('[data-stack-row-retry]').exists()).toBe(false)
    const failure = messages.items.find(item => item.text === RAW_IPC_MESSAGE)
    expect(failure?.action).toBeDefined()
    await failure?.action?.run()
    await flushPromises()
    expect(wrapper.find('[data-stack-row-load-error]').exists()).toBe(false)
  })

  it('tracks one branch reconciliation without inline checking copy', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    let finish!: (value: ReturnType<typeof ok>) => void
    mockCommands.reconcileStack.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const { wrapper, tasks } = panel(liveTips([stack]))
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    await vi.waitFor(() => expect(mockCommands.reconcileStack).toHaveBeenCalledTimes(1))
    expect(begin.mock.calls.filter(([start]) => start.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(STACK_ROW_COPY.checkingStates)
    const task = tasks.tasks.find(item => item.subject === STACK_ROW_COPY.checkingStates)
    expect(task).toBeDefined()
    finish(ok(stack.nodes.map(node => ({ branchName: node.branchName, outcome: { kind: 'inSync' as const } }))))
    await flushPromises()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('tracks a reconciliation retry from failure through its pending request', async () => {
    const stack = linearStackFixture()
    mockCommands.listStacksForRepository.mockResolvedValue(listing([stack]))
    mockCommands.reconcileStack.mockResolvedValueOnce(ipcFailure())
    const { wrapper, store, tasks } = panel(liveTips([stack]))
    await flushPromises()
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.message).toBe(RAW_IPC_MESSAGE)
    expect(tasks.tasks.filter(task => task.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.text === RAW_IPC_MESSAGE)).toHaveLength(1)

    let finish!: (value: ReturnType<typeof ok>) => void
    mockCommands.reconcileStack.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const begin = vi.spyOn(tasks, 'begin')
    const retry = store.reconcile(repoPath, stack)
    expect(mockCommands.reconcileStack).toHaveBeenCalledTimes(2)
    expect(store.stateFor(repoPath).reconciliationPending[stack.id]).toBe(true)
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]).toBeUndefined()
    expect(tasks.tasks.filter(task => task.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(1)
    expect(begin.mock.calls.filter(([start]) => start.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(1)

    finish(ok(stack.nodes.map(node => ({ branchName: node.branchName, outcome: { kind: 'inSync' as const } }))))
    await retry
    await flushPromises()
    expect(store.stateFor(repoPath).reconciliationPending[stack.id]).toBeUndefined()
    expect(tasks.tasks.filter(task => task.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(0)
    expect(begin.mock.calls.filter(([start]) => start.subject === STACK_ROW_COPY.checkingStates)).toHaveLength(1)
    wrapper.unmount()
  })

})
