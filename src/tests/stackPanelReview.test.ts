import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import { useStacksStore } from '@/stores/stacks'
import { useRepositoryStore } from '@/stores/repository'
import { STACK_NODE_VERDICT_LABELS, STACK_RESTORE_POINT_REFUSAL_COPY, STACK_UNIMPORTABLE_REASON_LABELS } from '@/constants/stacks'
import { STACK_IMPORT_VIEW_COPY } from '@/constants/stackImportView'
import { STACK_OUTCOME_LABELS, STACK_VERDICT_COLORS, STACK_VIEW_COPY } from '@/constants/stackView'
import { diamondStackFixture, graphiteImportPreviewFixture, linearStackFixture, stackNodePreview, stackPreviewFixture, stackOperationFixture, stackPause } from '@/tests/support/stackFixtures'
import type { Stack, StackNodeOutcome } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ getStackProviderProjection: vi.fn(), reconcileStack: vi.fn(), listIncompleteStackOperations: vi.fn(), listRecoverableStackOperations: vi.fn(), listStacksForRepository: vi.fn(), stackRevision: vi.fn(), listStackRestorePoints: vi.fn(), getStackOperation: vi.fn() }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})

enableAutoUnmount(afterEach)
const repoPath = '/qa/review'
const outcomes: StackNodeOutcome[] = [
  { kind: 'inSync' }, { kind: 'parentMoved', movedParents: ['main'] },
  { kind: 'tipMovedExternally' }, { kind: 'parentMovedAndTipMovedExternally', movedParents: ['main'] },
  { kind: 'parentMerged', mergedParents: [{ parentBranch: 'main', mergeKind: 'squash' }] },
  { kind: 'conflicted' }, { kind: 'orphaned' },
  { kind: 'joinBlocked', unmergedSecondaryParents: ['feature/c'] },
]

function setup(restart = false) {
  const pinia = createPinia()
  setActivePinia(pinia)
  const stacks = useStacksStore()
  useRepositoryStore(pinia).$patch({ repoPath, loadState: 'ready' })
  const reconcile = stacks.reconcile
  for (const action of ['load', 'loadRecoveries', 'loadRestorePoints', 'detectImportable', 'checkUpstreamMerges', 'loadJoinNavigation', 'readBranchSummaries', 'reconcile'] as const) {
    if (restart && ['load', 'loadRecoveries', 'loadRestorePoints'].includes(action)) continue
    vi.spyOn(stacks, action).mockResolvedValue(undefined)
  }
  const stack = diamondStackFixture()
  const state = stacks.repoState(repoPath)
  if (!restart) {
    state.stacks = [stack]
    state.selectedStackId = stack.id
    state.loadState = 'ready'
  }
  const wrapper = mount(GcStackPanel, { attachTo: document.body, props: { repoPath }, global: { plugins: [pinia] } })
  return { stacks, state, stack, wrapper, reconcile }
}

beforeEach(() => {
  vi.clearAllMocks()
  mocks.stackRevision.mockResolvedValue({ status: 'ok', data: 0 })
  mocks.getStackProviderProjection.mockImplementation(async (_repoPath: string, stack: Stack) => ({
    status: 'ok', data: {
      stackId: stack.id, nativeChildByBranch: {}, nativeChains: [], baseChains: [],
      changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
    },
  }))
})
afterEach(() => { document.body.innerHTML = '' })

describe('stack panel review regressions', () => {
  it('rebuilds a fresh repository timeline from IPC with completed restack Undo', async () => {
    const completed = stackOperationFixture({ id: 'completed', updatedAtUnixMs: 100 })
    const running = stackOperationFixture({ id: 'running', state: { kind: 'running' }, updatedAtUnixMs: 200 })
    const uncertain = stackOperationFixture({ id: 'uncertain', kind: 'submit', state: { kind: 'failed', detail: 'Delivery unknown' }, updatedAtUnixMs: 300 })
    uncertain.steps[0]!.state = 'uncertain'
    const point = { operationId: completed.id, stackId: completed.stackId, branches: [{ branchName: 'feature/b', targetOid: 'a'.repeat(40) }], writtenAtUnixMs: 100, status: { kind: 'restorable' } }
    mocks.listStacksForRepository.mockResolvedValue({ status: 'ok', data: { stacks: [diamondStackFixture()], candidates: [], rejected: [], discoveryState: 'available' } })
    mocks.listIncompleteStackOperations.mockResolvedValue({ status: 'ok', data: [running, uncertain] })
    mocks.listRecoverableStackOperations.mockResolvedValue({ status: 'ok', data: [uncertain, running] })
    mocks.listStackRestorePoints.mockResolvedValue({ status: 'ok', data: [point] })
    mocks.getStackOperation.mockResolvedValue({ status: 'ok', data: completed })
    const { wrapper, stacks } = setup(true)
    await flushPromises()
    const ids = () => wrapper.findAll('[data-stack-timeline-operation]').map((row) => row.attributes('data-stack-timeline-operation'))
    expect(ids()).toEqual(['uncertain', 'running', 'completed'])
    expect(mocks.getStackOperation).toHaveBeenCalledWith(repoPath, completed.id)
    const entry = wrapper.get('[data-stack-timeline-operation="completed"]')
    expect(entry.text()).toContain('Undo')
    await entry.findAll('button')[1]!.trigger('click')
    expect(stacks.stateFor(repoPath).operation?.id).toBe(completed.id)
    expect(wrapper.find('[data-ui="stacks.undo-confirm"]').exists()).toBe(true)
    await stacks.loadRecoveries(repoPath)
    await stacks.loadRestorePoints(repoPath)
    await flushPromises()
    expect(ids()).toEqual(['uncertain', 'running', 'completed'])
  })

  it.each([
    { status: 'error', error: { code: 'ipc', message: 'Journal unavailable' } },
    { status: 'ok', data: null },
    { status: 'ok', data: stackOperationFixture({ id: 'wrong-operation' }) },
    { status: 'ok', data: stackOperationFixture({ id: 'saved', stackId: 'wrong-stack' }) },
    new Error('Journal lookup rejected'),
  ])('isolates a failed journal lookup between completed restacks %#', async (result) => {
    const { stacks, state, wrapper, stack } = setup()
    await flushPromises()
    vi.mocked(stacks.loadRestorePoints).mockRestore()
    const before = stackOperationFixture({ id: 'before', updatedAtUnixMs: 100 })
    const after = stackOperationFixture({ id: 'after', updatedAtUnixMs: 300 })
    const points = [before.id, 'saved', after.id].map((operationId, index) => ({
      operationId, stackId: stack.id,
      branches: [{ branchName: 'feature/b', targetOid: 'a'.repeat(40) }],
      writtenAtUnixMs: (index + 1) * 100, status: { kind: 'restorable' },
    }))
    mocks.listStackRestorePoints.mockResolvedValue({ status: 'ok', data: points })
    mocks.getStackOperation.mockResolvedValueOnce({ status: 'ok', data: before })
    if (result instanceof Error) mocks.getStackOperation.mockRejectedValueOnce(result)
    else mocks.getStackOperation.mockResolvedValueOnce(result)
    mocks.getStackOperation.mockResolvedValueOnce({ status: 'ok', data: after })
    await stacks.loadRestorePoints(repoPath)
    await flushPromises()
    expect(mocks.getStackOperation.mock.calls).toEqual([
      [repoPath, before.id], [repoPath, 'saved'], [repoPath, after.id],
    ])
    expect(state.restorePointLoadState).toBe('ready')
    expect(state.restorePointError).toBeNull()
    expect(Object.keys(state.restorePointOperationErrors)).toEqual(['saved'])
    expect(state.operationsByStack[stack.id]).toEqual([after, before])
    const entries = wrapper.findAll('[data-stack-timeline-operation]')
    expect(entries).toHaveLength(2)
    expect(entries.map((entry) => entry.attributes('data-stack-timeline-operation'))).toEqual(['after', 'before'])
    for (const entry of entries) expect(entry.text()).toContain('Undo')
    expect(wrapper.get('[data-stack-restore-point="saved"] [data-stack-restore-operation-error]').text())
      .toContain(state.restorePointOperationErrors.saved!.message)
    expect(wrapper.get('[data-stack-restore-point="saved"]').find('[data-stack-restore-action]').exists()).toBe(false)
    mocks.getStackOperation.mockResolvedValueOnce({ status: 'ok', data: before })
      .mockResolvedValueOnce({ status: 'ok', data: stackOperationFixture({ id: 'saved' }) })
      .mockResolvedValueOnce({ status: 'ok', data: after })
    await stacks.loadRestorePoints(repoPath)
    expect(state.restorePointOperationErrors).toEqual({})
    expect(state.operationsByStack[stack.id]).toHaveLength(3)
  })

  it.each(['invalidRef', 'operationUnavailable'] as const)('keeps %s refusal and records every available operation', async (reason) => {
    const { stacks, state, wrapper, stack } = setup()
    await flushPromises()
    vi.mocked(stacks.loadRestorePoints).mockRestore()
    const before = stackOperationFixture({ id: 'before', updatedAtUnixMs: 100 })
    const after = stackOperationFixture({ id: 'after', updatedAtUnixMs: 300 })
    const unfinished = stackOperationFixture({ id: 'unfinished', state: { kind: 'running' }, updatedAtUnixMs: 400 })
    const points = [before.id, 'unavailable', after.id, unfinished.id].map((operationId) => ({
      operationId, stackId: stack.id, writtenAtUnixMs: 100,
      branches: operationId === 'unavailable' && reason === 'invalidRef' ? [] : [{ branchName: 'feature/b', targetOid: 'a'.repeat(40) }],
      status: operationId === 'unavailable' ? { kind: 'refused', reason } : { kind: 'restorable' },
    }))
    mocks.listStackRestorePoints.mockResolvedValue({ status: 'ok', data: points })
    mocks.getStackOperation.mockResolvedValueOnce({ status: 'ok', data: before })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'Missing journal' } })
      .mockResolvedValueOnce({ status: 'ok', data: after })
      .mockResolvedValueOnce({ status: 'ok', data: unfinished })
    await stacks.loadRestorePoints(repoPath)
    await flushPromises()
    expect(mocks.getStackOperation).toHaveBeenCalledTimes(4)
    expect(state.restorePointLoadState).toBe('ready')
    expect(state.operationsByStack[stack.id]).toEqual([unfinished, after, before])
    expect(state.restorePoints).toHaveLength(4)
    expect(wrapper.get('[data-stack-restore-point="unavailable"] [data-stack-restore-refused]').text())
      .toContain(STACK_RESTORE_POINT_REFUSAL_COPY[reason])
  })

  it.each([
    stackOperationFixture({ id: 'running', state: { kind: 'running' } }),
    stackOperationFixture({ id: 'submission', kind: 'submit' }),
  ])('records fetched $id operations even when the restore point is refused', async (operation) => {
    const { stacks, state, wrapper, stack } = setup()
    await flushPromises()
    vi.mocked(stacks.loadRestorePoints).mockRestore()
    mocks.listStackRestorePoints.mockResolvedValue({ status: 'ok', data: [{
      operationId: operation.id, stackId: stack.id, writtenAtUnixMs: 100,
      branches: [{ branchName: 'feature/b', targetOid: 'a'.repeat(40) }],
      status: { kind: 'refused', reason: 'operationMismatch' },
    }] })
    mocks.getStackOperation.mockResolvedValue({ status: 'ok', data: operation })
    await stacks.loadRestorePoints(repoPath)
    await flushPromises()
    expect(state.operationsByStack[stack.id]).toEqual([operation])
    expect(wrapper.findAll('[data-stack-timeline-operation]')).toHaveLength(1)
    expect(wrapper.get(`[data-stack-restore-point="${operation.id}"] [data-stack-restore-refused]`).text())
      .toContain(STACK_RESTORE_POINT_REFUSAL_COPY.operationMismatch)
  })

  it('shows uncertain submission guidance without offering Recover', async () => {
    const { stacks, wrapper } = setup()
    const operation = stackOperationFixture({ kind: 'submit', state: { kind: 'failed', detail: 'Delivery unknown' } })
    operation.steps[0]!.state = 'uncertain'
    stacks.recordOperation(repoPath, operation)
    await flushPromises()
    const entries = wrapper.findAll('[data-stack-timeline-operation]')
    expect(entries).toHaveLength(1)
    expect(entries[0]!.text()).toContain('Submission · Uncertain')
    expect(entries[0]!.text()).toContain(STACK_VIEW_COPY.uncertainSubmissionGuidance)
    expect(entries[0]!.findAll('button').map((button) => button.text())).toEqual([`${STACK_VIEW_COPY.collapsedGlyph}Submission · Uncertain`])
  })

  it('does not show another stack’s upstream merge warning in the selected stack', async () => {
    const { state, stack, wrapper } = setup()
    state.upstreamMergeBanner = {
      stackId: 'other-stack', edge: { ...stack.edges[0]!, childBranch: 'other/child' },
      newBaseBranch: 'main', parentTipOid: 'a'.repeat(40),
      detection: { kind: 'merged', mergeKind: 'squash', matched: [] },
    }
    await flushPromises()
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
    expect(wrapper.find('[data-ui="stacks.upstream-merge-banner"]').exists()).toBe(false)
    state.upstreamMergeBanner = { ...state.upstreamMergeBanner, stackId: stack.id, edge: stack.edges[0]! }
    await flushPromises()
    expect(wrapper.get('[data-ui="stacks.upstream-merge-banner"]').text()).toContain(stack.edges[0]!.childBranch)
  })

  it('does not redirect a stale pause selection to another branch', async () => {
    const { state, stacks, wrapper } = setup()
    const continueNode = vi.spyOn(stacks, 'continueNode').mockResolvedValue(true)
    stacks.recordOperation(repoPath, stackOperationFixture({ state: { kind: 'paused', pauses: [stackPause('feature/b'), stackPause('feature/c')] } }))
    state.selectedPauseBranch = 'feature/c'
    await flushPromises()
    expect(wrapper.get('[data-stack-pause-details]').text()).toContain('feature/c')
    if (state.operation?.state.kind !== 'paused') throw new Error('Missing paused operation')
    state.operation.state.pauses = [stackPause('feature/b')]
    await flushPromises()
    expect(wrapper.find('[data-stack-operation-state="paused"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-continue]').exists()).toBe(false)
    expect(continueNode).not.toHaveBeenCalled()
  })

  it('groups excluded records without a unique imported ancestor outside both incoming trees', async () => {
    const { state, wrapper } = setup()
    const first = linearStackFixture({ id: 'incoming-one' })
    const second = linearStackFixture({ id: 'incoming-two', nodes: [{ ...first.nodes[0]!, branchName: 'other/root' }], edges: [{ ...first.edges[0]!, childBranch: 'other/root' }] })
    state.importDetection = { kind: 'importable', tool: 'graphite', preview: graphiteImportPreviewFixture({
      stacks: [first, second], membershipChoices: [], unimportable: [
        { branchName: 'unowned', parentBranch: 'missing-parent', reason: 'forkNotAncestor' },
        { branchName: 'trunk-only', parentBranch: 'main', reason: 'forkNotAncestor' },
        { branchName: 'owned', parentBranch: 'other/root', reason: 'forkNotAncestor' },
      ],
    }) }
    await flushPromises()
    expect(wrapper.get('[data-stack-import-mini]').text()).not.toContain('unowned')
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    const trees = review.findAll('[data-stack-import-tree]')
    expect(trees).toHaveLength(2)
    for (const tree of trees) {
      expect(tree.text()).not.toContain('unowned')
      expect(tree.text()).not.toContain('trunk-only')
    }
    expect(review.get('[data-stack-import-tree="incoming-two"]').text()).toContain('owned')
    const unowned = review.get('[data-stack-import-unowned]')
    expect(unowned.text()).toContain(STACK_IMPORT_VIEW_COPY.unowned)
    expect(unowned.findAll('[data-stack-import-unimportable]')).toHaveLength(2)
    expect(unowned.text()).toContain('missing-parent')
    if (state.importDetection.kind !== 'importable') throw new Error('Missing import preview')
    const unownedText = unowned.text()
    state.importDetection.preview.stacks.reverse()
    await flushPromises()
    expect(review.get('[data-stack-import-unowned]').text()).toBe(unownedText)
    expect(review.get('[data-stack-import-tree="incoming-two"]').text()).toContain('owned')
  })

  it.each(['submit', 'import'] as const)('never offers restack mutations for a %s operation', async (kind) => {
    const { stacks, wrapper } = setup()
    stacks.recordOperation(repoPath, stackOperationFixture({ kind, state: { kind: 'completed' } }))
    await flushPromises()
    expect(wrapper.find('[data-stack-operation-state="completed"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-undo]').exists()).toBe(false)
    stacks.recordOperation(repoPath, stackOperationFixture({ kind, state: { kind: 'failed', detail: 'failed' } }))
    await flushPromises()
    expect(wrapper.find('[data-stack-operation-state="failed"]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-abort]').exists()).toBe(false)
  })

  it('retains every operation when selecting an older recovery and switching stacks', async () => {
    const { stacks, state, stack, wrapper } = setup()
    const older = stackOperationFixture({ id: 'older', updatedAtUnixMs: 100 })
    const newer = stackOperationFixture({ id: 'newer', updatedAtUnixMs: 200 })
    stacks.recordOperation(repoPath, older)
    stacks.recordOperation(repoPath, newer)
    await flushPromises()
    const ids = () => wrapper.findAll('[data-stack-timeline-operation]').map((row) => row.attributes('data-stack-timeline-operation'))
    expect(ids()).toEqual(['newer', 'older'])
    await wrapper.get('[data-stack-timeline-operation="older"] .sp-timeline-entry button:last-child').trigger('click')
    expect(state.operation?.id).toBe('older')
    expect(ids()).toEqual(['newer', 'older'])
    stacks.selectStack(repoPath, null)
    stacks.selectStack(repoPath, stack.id)
    expect(state.operation?.id).toBe('newer')
    stacks.recordOperation(repoPath, { ...older, updatedAtUnixMs: 300 })
    await flushPromises()
    expect(ids()).toEqual(['older', 'newer'])
  })

  it('selects an older loaded recovery without replacing the newer timeline entry', async () => {
    const { stacks, state, wrapper } = setup()
    const older = stackOperationFixture({ id: 'older', updatedAtUnixMs: 100 })
    const newer = stackOperationFixture({ id: 'newer', updatedAtUnixMs: 200 })
    stacks.recordOperation(repoPath, newer)
    vi.mocked(stacks.loadRecoveries).mockRestore()
    mocks.listIncompleteStackOperations.mockResolvedValue({ status: 'ok', data: [] })
    mocks.listRecoverableStackOperations.mockResolvedValue({ status: 'ok', data: [older] })
    await stacks.loadRecoveries(repoPath)
    await flushPromises()
    const ids = () => wrapper.findAll('[data-stack-timeline-operation]').map((row) => row.attributes('data-stack-timeline-operation'))
    expect(ids()).toEqual(['newer', 'older'])
    const history = JSON.stringify(state.operationsByStack)
    await wrapper.get('[data-stack-timeline-operation="older"] .sp-timeline-entry button:last-child').trigger('click')
    expect(state.operation?.id).toBe('older')
    expect(ids()).toEqual(['newer', 'older'])
    expect(JSON.stringify(state.operationsByStack)).toBe(history)
    mocks.listRecoverableStackOperations.mockResolvedValue({ status: 'ok', data: [] })
    await stacks.loadRecoveries(repoPath)
    await flushPromises()
    expect(ids()).toEqual(['newer', 'older'])
  })

  it('keeps valid import membership visible alongside rejected parent records', async () => {
    const { state, wrapper } = setup()
    state.importDetection = { kind: 'importable', tool: 'graphite', preview: graphiteImportPreviewFixture({ membershipChoices: [], unimportable: [
      { branchName: 'feature/a', parentBranch: 'feature/c', reason: 'forkNotAncestor' },
      { branchName: 'feature/a', parentBranch: 'feature/b', reason: 'branchArchived' },
    ] }) }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    const row = review.get('[data-branch="feature/a"]')
    expect(row.get('.stack-lane-graph__state').text()).toContain(STACK_IMPORT_VIEW_COPY.newBranch)
    expect(row.get('.stack-lane-graph__state').classes()).not.toContain('text-red')
    expect(review.findAll('[data-stack-import-unimportable]')).toHaveLength(2)
    expect(review.get('[data-stack-import-unimportable-parent="feature/c"]').text()).toContain('feature/c')
    expect(review.get('[data-stack-import-unimportable-parent="feature/b"]').text()).toContain('feature/b')
    const original = review.get('[data-stack-import-unimportable-parent="feature/c"]').element
    if (state.importDetection.kind !== 'importable') throw new Error('Missing import preview')
    state.importDetection.preview.unimportable.reverse()
    await flushPromises()
    expect(review.get('[data-stack-import-unimportable-parent="feature/c"]').element).toBe(original)
  })

  it('preserves distinct binding hints for one branch when their order changes', async () => {
    const { state, wrapper } = setup()
    state.importDetection = { kind: 'importable', tool: 'graphite', preview: graphiteImportPreviewFixture({ bindingHints: [
      { branchName: 'feature/a', changeRequestNumber: 101 },
      { branchName: 'feature/a', changeRequestNumber: 102 },
    ] }) }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const hints = () => wrapper.findAll('#stack-import-review [data-stack-import-binding-hint]')
    expect(hints()).toHaveLength(2)
    const original = hints()[0]!.element
    if (state.importDetection.kind !== 'importable') throw new Error('Missing import preview')
    state.importDetection.preview.bindingHints.reverse()
    await flushPromises()
    expect(hints()).toHaveLength(2)
    expect(hints()[1]!.element).toBe(original)
    expect(hints()[1]!.text()).toContain('101')
  })

  it('renders a linear Graphite import preview in one straight lane', async () => {
    const { state, wrapper } = setup()
    const base = linearStackFixture()
    const stack = linearStackFixture({
      id: 'linear-graphite-import',
      nodes: ['t/a', 't/b', 't/c'].map((branchName) => ({ ...base.nodes[0]!, branchName })),
      edges: [['t/a', 'main'], ['t/b', 't/a'], ['t/c', 't/b']]
        .map(([childBranch, parentBranch]) => ({ ...base.edges[0]!, childBranch, parentBranch })),
    })
    state.importDetection = {
      kind: 'importable', tool: 'graphite',
      preview: graphiteImportPreviewFixture({ stacks: [stack], unimportable: [] }),
    }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    const dots = review.findAll('circle')
    expect(stack.nodes.length).toBeGreaterThan(1)
    expect(dots).toHaveLength(stack.nodes.length + 1)
    expect(new Set(dots.map((dot) => dot.attributes('cx'))).size).toBe(1)
  })

  it('keeps the real teleported import review visible after opening it', async () => {
    const { state, wrapper } = setup()
    state.importDetection = { kind: 'importable', tool: 'graphite', preview: graphiteImportPreviewFixture() }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    expect(review.isVisible()).toBe(true)
    expect(wrapper.get('[data-stack-build-preview]').isVisible()).toBe(false)
  })

  it('draws the excluded Graphite branch and recorded fork edge in the import review', async () => {
    const { state, wrapper } = setup()
    const preview = graphiteImportPreviewFixture({ unimportable: [
      { branchName: 'feature/bad-fork', parentBranch: 'feature/a', reason: 'forkNotAncestor' },
    ] })
    state.importDetection = { kind: 'importable', tool: 'graphite', preview }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    expect(review.findAll('[data-branch="feature/bad-fork"]')).toHaveLength(1)
    expect(review.get('[data-branch="feature/bad-fork"]').text()).toContain(STACK_UNIMPORTABLE_REASON_LABELS.forkNotAncestor)
    const edge = review.get('path[data-stack-edge-child="feature/bad-fork"]')
    expect(edge.attributes('data-stack-edge-parent')).toBe('feature/a')
    expect(edge.classes()).toContain('is-unimportable')
    expect(review.findAll('circle.is-unimportable')).toHaveLength(1)
    expect(preview.stacks.flatMap((stack) => stack.nodes).some((node) => node.branchName === 'feature/bad-fork')).toBe(false)
  })

  it.each(outcomes)('renders known $kind reconciliation without Not checked', async (outcome) => {
    const { state, stack, wrapper, stacks } = setup()
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome }))
    await flushPromises()
    expect(stacks.reconcile).toHaveBeenCalledWith(repoPath, stack)
    const row = wrapper.get('[data-branch="feature/a"]')
    expect(row.text()).toContain(STACK_OUTCOME_LABELS[outcome.kind])
    expect(row.text()).not.toContain('Not checked')
  })

  it('shows a failed refresh instead of previous node outcomes and cached join gates', async () => {
    const { state, stack, wrapper, reconcile } = setup()
    await flushPromises()
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'inSync' } }))
    state.joinNavigation['feature/join'] = {
      stackId: stack.id, branchName: 'feature/join', position: { index: 3, count: 5 },
      parents: [], children: [], join: { gateOpen: false, secondaryParents: [] },
    }
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/a"]').text()).toContain(STACK_OUTCOME_LABELS.inSync)
    mocks.reconcileStack.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'refresh unavailable' } })
    await reconcile(repoPath, stack)
    await flushPromises()
    expect(mocks.reconcileStack).toHaveBeenCalledWith(repoPath, stack)
    expect(wrapper.findAll('[data-branch] [data-stack-row-error]')).toHaveLength(stack.nodes.length)
    expect(wrapper.get('p[data-stack-row-error]').text()).toContain('refresh unavailable')
    expect(wrapper.get('[data-stack-row-error="feature/a"]').text()).toContain('refresh unavailable')
    expect(stack.nodes).toHaveLength(5)
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
    expect(wrapper.findAll('[data-branch] [data-stack-outcome]')).toHaveLength(0)
    expect(wrapper.find('[data-stack-join-gate]').exists()).toBe(false)
    expect(wrapper.get('[data-branch="feature/join"]').text()).toContain('Not checked')
    let finish!: (value: unknown) => void
    const recovered = { status: 'ok', data: stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'orphaned' } })) }
    mocks.reconcileStack.mockResolvedValue(recovered)
    mocks.reconcileStack.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const retry = reconcile(repoPath, stack)
    await flushPromises()
    expect(wrapper.get('[data-stack-row-error="feature/a"]').text()).toContain('refresh unavailable')
    expect(wrapper.find('[data-stack-join-gate]').exists()).toBe(false)
    finish(recovered)
    await retry
    await flushPromises()
    expect(wrapper.find('[data-stack-row-error="feature/a"]').exists()).toBe(false)
    expect(wrapper.get('[data-branch="feature/a"] [data-stack-outcome]').attributes('data-stack-outcome')).toBe('orphaned')
  })

  it('numbers recorded c, b siblings in the same order as backend restack steps', async () => {
    const { state, stack, wrapper, stacks } = setup()
    await flushPromises()
    const byBranch = new Map(stack.nodes.map((node) => [node.branchName, node]))
    state.stacks[0]!.nodes = ['feature/a', 'feature/c', 'feature/b'].map((branch) => byBranch.get(branch)!)
    state.stacks[0]!.edges = ['feature/a', 'feature/c', 'feature/b'].map((branch) => stack.edges.find((edge) => edge.childBranch === branch)!)
    expect(stack.nodes.map((node) => node.branchName)).toEqual(['feature/a', 'feature/c', 'feature/b'])
    expect(stack.edges.map((edge) => edge.childBranch)).toEqual(['feature/a', 'feature/c', 'feature/b'])
    await flushPromises()
    vi.mocked(stacks.reconcile).mockRestore()
    const engineOrder = ['feature/a', 'feature/b', 'feature/c']
    mocks.reconcileStack.mockResolvedValue({ status: 'ok', data: engineOrder.map((branchName) => ({ branchName, outcome: { kind: 'inSync' } })) })
    await stacks.reconcile(repoPath, stack)
    const operation = stackOperationFixture()
    state.operation = { ...operation, stackId: stack.id, steps: operation.steps.slice(0, 2) }
    await flushPromises()
    await wrapper.findAll('.sp-mode-row button')[2]!.trigger('click')
    expect(wrapper.get('[data-branch="feature/b"] .stack-lane-graph__step').text()).toBe('2')
    expect(wrapper.get('[data-branch="feature/c"] .stack-lane-graph__step').text()).toBe('3')
    const steps = wrapper.findAll('[data-stack-step-table] tbody tr')
    expect(steps).toHaveLength(2)
    expect(steps.map((row) => row.findAll('td')[1]!.text())).toEqual(['feature/b', 'feature/c'])
  })

  it('prefers refreshed reconciliation to cached join navigation', async () => {
    const { state, stack, wrapper } = setup()
    state.joinNavigation['feature/join'] = {
      stackId: stack.id, branchName: 'feature/join', position: { index: 3, count: 5 },
      parents: [], children: [], join: { gateOpen: false, secondaryParents: [] },
    }
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'orphaned' } }))
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/join"] [data-stack-outcome]').attributes('data-stack-outcome')).toBe('orphaned')
  })

  it('previews the selected subtree with the existing store actions and busy guards', async () => {
    const { wrapper, stacks, stack, state } = setup()
    const restack = vi.spyOn(stacks, 'previewRestack').mockResolvedValue(true)
    const submit = vi.spyOn(stacks, 'previewSubmission').mockResolvedValue(true)
    await flushPromises()
    await wrapper.get('[data-branch="feature/b"] .stack-lane-graph__name').trigger('click')
    await wrapper.get('[data-stack-restack-subtree]').trigger('click')
    expect(restack).toHaveBeenCalledWith(repoPath, stack, 'feature/b')
    await wrapper.get('[data-stack-submit-subtree]').trigger('click')
    expect(submit).toHaveBeenCalledWith(repoPath, stack, 'feature/b')
    state.applyBusy = true
    await flushPromises()
    expect(wrapper.get('[data-stack-restack-subtree]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-stack-submit-subtree]').attributes('disabled')).toBeDefined()
  })

  it('shows preview verdicts and colors ahead of reconciled overview outcomes', async () => {
    const { state, stack, wrapper } = setup()
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'inSync' } }))
    state.preview = stackPreviewFixture(stack.id, [stackNodePreview('feature/a', 'needsResolution')])
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/a"]').text()).toContain(STACK_NODE_VERDICT_LABELS.needsResolution)
    expect(wrapper.get('circle').attributes('style')).toBeDefined()
    expect(wrapper.html()).toContain(STACK_VERDICT_COLORS.needsResolution)
  })
})
