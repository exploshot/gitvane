import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackImportOffer from '@/components/organisms/GcStackImportOffer.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { GRAPHITE_CAPTURED_BRANCHES, graphiteForkImportPreviewFixture, graphiteLongNameImportPreviewFixture } from '@/components/molecules/__tests__/graphiteImportFixtures'
import type { ForeignStackProbeResult } from '@/composables/useStackPlan'
import { STACK_COPY } from '@/constants/stacks'
import { STACK_IMPORT_VIEW_COPY } from '@/constants/stackImportView'
import { STACK_GRAPH_COPY } from '@/constants/stackGraph'
import { ipcForeignStackSource, useStacksStore } from '@/stores/stacks'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import {
  diamondStackFixture, graphiteImportPreviewFixture, GRAPHITE_TOOL,
  partiallyRetainedImportPreviewFixture,
} from '@/tests/support/stackFixtures'
import type { IpcError } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ previewStackImport: vi.fn(), confirmStackImport: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: mocks }))

enableAutoUnmount(afterEach)

const REPO_PATH = '/qa/import-offers'
const IMPORT_FAILURE_MESSAGE = 'Import confirmation failed'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise
    reject = rejectPromise
  })
  return { promise, resolve, reject }
}

describe('foreign stack import offer priority', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    setActivePinia(createPinia())
    mocks.previewStackImport.mockReset()
    mocks.confirmStackImport.mockReset()
  })

  it('tracks import detection in Background jobs without inline progress', async () => {
    const pending = deferred<ForeignStackProbeResult[]>()
    const store = useStacksStore()
    const tasks = useBackgroundTasksStore()
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    const detection = store.detectImportable(REPO_PATH, { detect: () => pending.promise })
    expect(tasks.tasks.filter((task) => task.subject === STACK_COPY.importDetectionProgress)).toHaveLength(1)
    expect(wrapper.find('[data-ui="stacks.import-busy"]').exists()).toBe(false)
    pending.resolve([])
    await detection
    expect(tasks.tasks.filter((task) => task.subject === STACK_COPY.importDetectionProgress)).toHaveLength(0)
  })

  it('shows a pending import before the handoff and exposes Dismiss when the offer is dismissed', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    const preview = graphiteImportPreviewFixture()
    state.showHandoffNotice = true
    state.handoffTool = 'ghStack'
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    expect(wrapper.find('[data-ui="stacks.import-offer"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.import-handoff"]').exists()).toBe(false)
    await wrapper.get('[data-stack-dismiss-import]').trigger('click')
    expect(wrapper.get('[data-stack-dismiss-handoff]').text()).toBe('Dismiss')
    expect(STACK_COPY.importHandoffDismiss).toBe('Dismiss')
    await wrapper.get('[data-stack-dismiss-handoff]').trigger('click')
    expect(state.showHandoffNotice).toBe(false)
  })

  it('NGG-914 shows a detection warning alongside successful handoff and retries the read', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    state.showHandoffNotice = true
    state.handoffTool = 'ghStack'
    state.importDetectionError = { code: 'ipc', message: 'detection unavailable' }
    const confirm = vi.spyOn(store, 'confirmImport')
    const preview = graphiteImportPreviewFixture()
    mocks.previewStackImport.mockImplementation(async (_path: string, tool: string) => ({
      status: 'ok', data: tool === GRAPHITE_TOOL ? preview : null,
    }))
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    expect(wrapper.get('[data-ui="stacks.import-handoff"]').text()).toContain(STACK_COPY.importHandoff('gh-stack'))
    expect(wrapper.find('[data-stack-import-detection-error]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-import-error]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="stacks.import.confirm"]').exists()).toBe(false)
    await wrapper.get('[data-stack-retry-import-detection]').trigger('click')
    await flushPromises()

    expect(mocks.previewStackImport).toHaveBeenCalledTimes(3)
    expect(confirm).not.toHaveBeenCalled()
    expect(wrapper.find('[data-stack-import-detection-error]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="stacks.import-offer"]').exists()).toBe(true)
    expect(state.importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview })
    expect(state.showHandoffNotice).toBe(true)
  })

  describe.each(['offer', 'error'] as const)('NGG-914 latest retry returns %s', (latestResult) => {
    it.each(['offer', 'failed', 'rejected'] as const)(
      'ignores an older %s completion after the newer retry',
      async (olderResult) => {
        const store = useStacksStore()
        const state = store.repoState(REPO_PATH)
        state.importDetectionError = { code: 'ipc', message: 'retry needed' }
        const older = deferred<ForeignStackProbeResult[]>()
        const newer = deferred<ForeignStackProbeResult[]>()
        const detect = vi.spyOn(ipcForeignStackSource, 'detect')
          .mockReturnValueOnce(older.promise)
          .mockReturnValueOnce(newer.promise)
        const preview = graphiteImportPreviewFixture()
        expect(preview.stacks.length).toBeGreaterThan(0)
        const latestOffer = { kind: 'importable' as const, tool: GRAPHITE_TOOL, preview }
        const latestError: IpcError = { code: 'ipc', message: 'latest scan failed' }
        const olderError: IpcError = { code: 'ipc', message: 'older scan failed' }
        const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
        const messageCount = useMessagesStore().items.length

        await wrapper.get('[data-stack-retry-import-detection]').trigger('click')
        expect(detect).toHaveBeenCalledTimes(1)
        const latestScan = store.detectImportable(REPO_PATH)
        expect(detect).toHaveBeenCalledTimes(2)
        if (latestResult === 'offer') newer.resolve([latestOffer])
        else newer.reject(latestError)
        await latestScan
        await flushPromises()

        expect(state.importDetection).toEqual(latestResult === 'offer' ? latestOffer : { kind: 'none' })
        expect(state.importDetectionError).toEqual(latestResult === 'offer' ? null : latestError)
        expect(state.importDetectionBusy).toBe(false)
        if (olderResult === 'rejected') older.reject(olderError)
        else if (olderResult === 'failed') older.resolve([{ kind: 'failed', tool: GRAPHITE_TOOL, error: olderError }])
        else older.resolve([{
          ...latestOffer,
          preview: { ...preview, snapshot: { ...preview.snapshot, digest: 'older-snapshot' } },
        }, { kind: 'busy', tool: 'ghStack', detail: 'older tool busy' }])
        await flushPromises()

        expect(state.importDetection).toEqual(latestResult === 'offer' ? latestOffer : { kind: 'none' })
        expect(state.importDetectionError).toEqual(latestResult === 'offer' ? null : latestError)
        expect(state.pendingImports).toEqual([])
        expect(state.importDetectionBusy).toBe(false)
        expect(wrapper.find('[data-ui="stacks.import-offer"]').exists()).toBe(latestResult === 'offer')
        expect(wrapper.find('[data-stack-import-detection-error]').exists()).toBe(false)
        if (latestResult === 'error') {
          const entry = useMessagesStore().items.at(-1)
          expect(useMessagesStore().items).toHaveLength(messageCount + 1)
          expect(entry?.severity).toBe('error')
          expect(entry?.text).toBe(latestError.message)
          expect(wrapper.find('[role="alert"]').exists()).toBe(false)
          expect(wrapper.text()).not.toContain(latestError.message)
          expect(wrapper.text()).not.toContain(entry?.text)
          expect(wrapper.get<HTMLButtonElement>('[data-stack-retry-import-detection]').element.disabled).toBe(false)
        }
      },
    )
  })

  it('NGG-914 keeps retry disabled until the latest scan settles and isolates repositories', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    state.importDetectionError = { code: 'ipc', message: 'retry needed' }
    const older = deferred<ForeignStackProbeResult[]>()
    const newer = deferred<ForeignStackProbeResult[]>()
    const latestFailureMessage = 'latest failure'
    const detect = vi.spyOn(ipcForeignStackSource, 'detect')
      .mockReturnValueOnce(older.promise)
      .mockReturnValueOnce(newer.promise)
      .mockResolvedValueOnce([])
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-retry-import-detection]').trigger('click')
    expect(wrapper.get<HTMLButtonElement>('[data-stack-retry-import-detection]').element.disabled).toBe(true)
    await wrapper.get('[data-stack-retry-import-detection]').trigger('click')
    expect(detect).toHaveBeenCalledTimes(1)
    const latestScan = store.detectImportable(REPO_PATH)
    await store.detectImportable(`${REPO_PATH}/other`)
    expect(detect).toHaveBeenCalledTimes(3)
    expect(store.stateFor(`${REPO_PATH}/other`).importDetectionBusy).toBe(false)
    older.reject({ code: 'ipc', message: 'stale failure' })
    await flushPromises()

    expect(state.importDetectionBusy).toBe(true)
    expect(wrapper.get<HTMLButtonElement>('[data-stack-retry-import-detection]').element.disabled).toBe(true)
    expect(state.importDetectionError?.message).toBe('retry needed')
    newer.reject({ code: 'ipc', message: latestFailureMessage })
    await latestScan
    await flushPromises()

    expect(state.importDetectionBusy).toBe(false)
    expect(state.importDetectionError?.message).toBe(latestFailureMessage)
    expect(wrapper.get<HTMLButtonElement>('[data-stack-retry-import-detection]').element.disabled).toBe(false)
    const entry = useMessagesStore().items.at(-1)
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expect(entry?.severity).toBe('error')
    expect(entry?.text).toBe(latestFailureMessage)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(latestFailureMessage)
    expect(wrapper.text()).not.toContain(entry?.text)
  })

  it.each(['rejected', 'error', 'malformed'] as const)(
    'NGG-914 offers a later tool alongside an earlier %s probe failure',
    async (failureKind) => {
      const store = useStacksStore()
      const state = store.repoState(REPO_PATH)
      const preview = graphiteImportPreviewFixture()
      expect(preview.stacks.length).toBeGreaterThan(0)
      const failure = { code: 'ipc', message: 'first tool unavailable' }
      mocks.previewStackImport.mockImplementation(async (_path: string, tool: string) => {
        if (tool === 'ghStack') {
          if (failureKind === 'rejected') throw failure
          if (failureKind === 'error') return { status: 'error', error: failure }
          return { status: 'ok', data: { invalid: true } }
        }
        return { status: 'ok', data: tool === GRAPHITE_TOOL ? preview : null }
      })
      state.showHandoffNotice = true
      state.handoffTool = 'ghStack'
      const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
      const errorCount = useMessagesStore().items.filter(item => item.severity === 'error').length

      await store.detectImportable(REPO_PATH)
      await flushPromises()

      expect(mocks.previewStackImport.mock.calls).toEqual([
        [REPO_PATH, 'ghStack'], [REPO_PATH, GRAPHITE_TOOL], [REPO_PATH, 'gitButler'],
      ])
      expect(state.importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview })
      expect(wrapper.find('[data-stack-import-detection-error]').exists()).toBe(false)
      const entry = useMessagesStore().items.find(item => item.severity === 'error')
      expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(errorCount + 1)
      expect(entry?.text).toContain(failureKind === 'malformed' ? STACK_COPY.ipcFailed : failure.message)
      expect(wrapper.find('[role="alert"]').exists()).toBe(false)
      expect(wrapper.text()).not.toContain(failure.message)
      expect(wrapper.text()).not.toContain(entry?.text)
      expect(wrapper.find('[data-ui="stacks.import-offer"]').exists()).toBe(true)
      expect(wrapper.find('[data-ui="stacks.import-handoff"]').exists()).toBe(false)
      await wrapper.get('[data-stack-open-import-preview]').trigger('click')
      expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(true)
    },
  )

  it('NGG-926 marks retained membership read-only while offering newly discovered branches', async () => {
    const state = useStacksStore().repoState(REPO_PATH)
    const preview = graphiteImportPreviewFixture({ membershipChoices: [] })
    expect(preview.stacks).toHaveLength(2)
    const retained = preview.stacks[0]!
    const discovered = preview.stacks[1]!
    expect(retained.nodes.length).toBeGreaterThan(0)
    expect(discovered.nodes.length).toBeGreaterThan(0)
    state.stacks = [retained]
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')

    expect(wrapper.findAll('[data-stack-import-retained]')).toHaveLength(retained.nodes.length)
    for (const node of retained.nodes) {
      expect(wrapper.findAll(`[data-stack-import-node="${node.branchName}"]`)).toHaveLength(1)
      expect(wrapper.get(`[data-stack-import-retained="${node.branchName}"]`).text())
        .toBe('Already imported — existing membership retained')
      expect(wrapper.find(`[data-stack-import-membership="${node.branchName}"]`).exists()).toBe(false)
    }
    for (const node of discovered.nodes) {
      expect(wrapper.find(`[data-stack-import-retained="${node.branchName}"]`).exists()).toBe(false)
    }
  })

  it('NGG-937 separates retained badges and counts only groups with importable branches', async () => {
    const state = useStacksStore().repoState(REPO_PATH)
    const preview = partiallyRetainedImportPreviewFixture()
    expect(preview.stacks).toHaveLength(2)
    const retained = preview.stacks[0]!
    expect(retained.nodes).toHaveLength(3)
    expect(preview.stacks[1]!.nodes).toHaveLength(1)
    state.stacks = [retained]
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')

    expect(wrapper.get('[data-stack-import-stack-count]').text()).toBe(STACK_COPY.importPreviewStacks(1))
    expect(wrapper.findAll('[data-stack-import-tree]')).toHaveLength(2)
    expect(wrapper.findAll('[data-stack-import-retained]')).toHaveLength(3)
    for (const node of retained.nodes) {
      expect(wrapper.get(`[data-stack-import-retained="${node.branchName}"]`).classes()).toContain('ml-gc-4')
    }

    state.stacks = [{ ...retained, nodes: retained.nodes.slice(1) }]
    await flushPromises()
    expect(wrapper.get('[data-stack-import-stack-count]').text()).toBe(STACK_COPY.importPreviewStacks(2))
    expect(wrapper.findAll('[data-stack-import-retained]').map((badge) => badge.attributes('data-stack-import-retained')))
      .toEqual(['feature/c', 'feature/b'])
    expect(wrapper.find('[data-stack-import-retained="feature/a"]').exists()).toBe(false)

    state.stacks = preview.stacks
    await flushPromises()
    expect(wrapper.get('[data-stack-import-stack-count]').text()).toBe(STACK_COPY.importPreviewStacks(0))
    expect(wrapper.findAll('[data-stack-import-retained]')).toHaveLength(4)
  })

  it.each([1, 3])('NGG-926 describes %i membership branches with matching grammar', async (count) => {
    const state = useStacksStore().repoState(REPO_PATH)
    const stack = diamondStackFixture()
    const preview = graphiteImportPreviewFixture({ stacks: [stack] })
    expect(stack.nodes.length).toBeGreaterThanOrEqual(count)
    preview.membershipChoices = stack.nodes.slice(0, count).map((node) => ({
      branchName: node.branchName, existingStackId: 'existing', importedStackId: stack.id, keep: 'existing',
    }))
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')

    expect(wrapper.findAll('[data-stack-import-membership]')).toHaveLength(count)
    expect(wrapper.get('[data-stack-import-membership-note]').text()).toBe(
      `${count === 1 ? 'This branch is' : 'These 3 branches are'} already in a GitVane stack. Choose which membership to keep.`,
    )
  })

  it('resets an open preview when advancing to another tool', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    const first = graphiteImportPreviewFixture()
    const second = graphiteImportPreviewFixture({ snapshot: { ...first.snapshot, tool: 'gitButler', digest: 'second-tool' } })
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview: first }
    state.pendingImports = [{ kind: 'importable', tool: 'gitButler', preview: second }]
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(true)

    store.dismissImportOffer(REPO_PATH)
    await flushPromises()

    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-open-import-preview]').exists()).toBe(true)
  })

  it('NGG-933 uses the recorded trees in the offer and import review', async () => {
    const state = useStacksStore().repoState(REPO_PATH)
    const preview = graphiteImportPreviewFixture({ stacks: [diamondStackFixture()] })
    expect(preview.stacks).toHaveLength(1)
    const unowned = [...preview.unimportable]
    expect(unowned).toHaveLength(2)
    const excludedChild = {
      branchName: 'feature/excluded-child', parentBranch: 'feature/a', reason: 'branchMissing' as const,
    }
    preview.unimportable.push(excludedChild)
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    expect(wrapper.get('[data-stack-import-mini]').findAllComponents(GcStackLaneGraph)).toHaveLength(1)
    expect(wrapper.getComponent(GcStackLaneGraph).props('stack')).toEqual(preview.stacks[0])
    expect(wrapper.getComponent(GcStackLaneGraph).props('unimportableItems')).toEqual([excludedChild])
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    expect(wrapper.find('[data-stack-import-mini]').exists()).toBe(false)
    expect(wrapper.findAllComponents(GcStackLaneGraph)).toHaveLength(1)
    expect(wrapper.getComponent(GcStackLaneGraph).props('unimportableItems')).toEqual(
      [excludedChild],
    )
    expect(wrapper.findAll('[data-stack-import-node]')).toHaveLength(preview.stacks[0]!.nodes.length)
    expect(wrapper.findAll('[data-stack-import-unimportable]')).toHaveLength(0)
    expect(wrapper.find('[data-stack-import-unowned]').exists()).toBe(false)
    expect(wrapper.get(`[data-stack-edge-child="${excludedChild.branchName}"]`)
      .attributes('data-stack-edge-parent')).toBe(excludedChild.parentBranch)
  })

  it('NGG-1985 renders independent import stacks on one trunk-rooted preview', () => {
    const { trunk, firstRoot, firstTip, secondRoot } = GRAPHITE_CAPTURED_BRANCHES
    const preview = graphiteForkImportPreviewFixture()
    expect(preview.stacks).toHaveLength(2)
    useStacksStore().repoState(REPO_PATH).importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    const mini = wrapper.get('[data-stack-import-mini]')
    expect(mini.findAllComponents(GcStackLaneGraph)).toHaveLength(1)
    const rows = mini.findAll('[data-branch]')
    expect(rows).toHaveLength(4)
    expect(rows.at(-1)?.attributes('data-branch')).toBe(trunk)
    const trunkEdges = mini.findAll(`[data-stack-edge-parent="${trunk}"]`)
    expect(trunkEdges).toHaveLength(2)
    expect(trunkEdges.map((edge) => edge.attributes('data-stack-edge-child')).sort()).toEqual([firstRoot, secondRoot].sort())
    expect(mini.get(`[data-stack-edge-child="${firstTip}"]`).attributes('data-stack-edge-parent')).toBe(firstRoot)
    expect(mini.text()).toContain(firstRoot)
    expect(mini.text()).toContain(firstTip)
    expect(mini.text()).toContain(secondRoot)
  })

  it('NGG-2008 presents one aligned import header, named frozen branches and sticky actions', async () => {
    const preview = graphiteImportPreviewFixture()
    expect(preview.stacks.length).toBeGreaterThan(0)
    expect(preview.bindingHints.length).toBeGreaterThan(0)
    expect(preview.frozenBranches.length).toBeGreaterThan(0)
    useStacksStore().repoState(REPO_PATH).importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    expect(wrapper.get('[data-stack-import-mini]').findAll('.stack-lane-graph__step')).toHaveLength(0)
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')

    const review = wrapper.get('[data-ui="stacks.import-preview"]')
    expect(review.classes()).toContain('p-gc-16')
    const trees = review.findAll('[data-stack-import-tree]')
    expect(trees).toHaveLength(preview.stacks.length)
    for (const tree of trees) {
      expect(tree.findAll('.stack-lane-graph__header')).toHaveLength(1)
      expect(tree.findAll('[role="columnheader"]')).toHaveLength(3)
      expect(tree.findAll('.stack-lane-graph__step')).toHaveLength(0)
      expect(tree.findAll('[role="columnheader"]').map(header => header.text()))
        .toEqual([STACK_GRAPH_COPY.branch, STACK_IMPORT_VIEW_COPY.membership, STACK_IMPORT_VIEW_COPY.providerBinding])
    }
    expect(review.find('[data-stack-import-binding-hint-count]').exists()).toBe(false)
    expect(review.findAll('[data-stack-import-binding-hint]')).toHaveLength(0)
    const frozen = review.findAll('[data-stack-import-frozen]')
    expect(frozen).toHaveLength(preview.frozenBranches.length)
    expect(frozen.map(branch => branch.text())).toEqual(preview.frozenBranches)
    expect(review.get('[data-stack-import-frozen-count]').text()).toContain(STACK_IMPORT_VIEW_COPY.frozenExplanation)
    const actions = review.get('.stack-import-actions')
    expect(actions.classes()).toEqual(expect.arrayContaining(['sticky', 'bottom-0']))
    expect(actions.find('[data-stack-confirm-import]').exists()).toBe(true)
    expect(actions.find('[data-stack-cancel-import-preview]').exists()).toBe(true)
  })

  it('NGG-1985 truncates the captured long branch on one line with its full name accessible', async () => {
    const branch = GRAPHITE_CAPTURED_BRANCHES.longName
    const preview = graphiteLongNameImportPreviewFixture()
    expect(preview.stacks).toHaveLength(1)
    const stack = preview.stacks[0]!
    useStacksStore().repoState(REPO_PATH).importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    const miniName = wrapper.get(`[data-stack-import-mini] [data-branch="${branch}"] .stack-lane-graph__name`)
    expect(miniName.classes()).toContain('truncate')
    expect(miniName.attributes('title')).toBe(branch)
    expect(miniName.attributes('aria-label')).toBe(branch)
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')

    const review = wrapper.get(`[data-stack-import-tree="${stack.id}"]`)
    expect(review.findAllComponents(GcStackLaneGraph)).toHaveLength(1)
    const reviewName = review.get(`[data-branch="${branch}"] .stack-lane-graph__name`)
    expect(reviewName.classes()).toContain('truncate')
    expect(reviewName.attributes('title')).toBe(branch)
    expect(reviewName.attributes('aria-label')).toBe(branch)
    expect(reviewName.text()).toBe(branch)
  })

  it('NGG-933 submits the selected existing or imported membership through the store', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    const preview = graphiteImportPreviewFixture()
    expect(preview.membershipChoices).toHaveLength(1)
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const confirm = vi.spyOn(store, 'confirmImport').mockResolvedValue(true)
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await wrapper.get('[data-stack-import-membership-option="feature/a:existing"]').trigger('click')
    expect(wrapper.find('[data-stack-confirm-import]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-cancel-import-preview]').exists()).toBe(true)
    await wrapper.get('[data-ui="stacks.import.confirm"]').trigger('click')
    await flushPromises()

    expect(confirm).toHaveBeenCalledTimes(1)
    expect(confirm).toHaveBeenCalledWith(REPO_PATH, preview, GRAPHITE_TOOL, [
      { ...preview.membershipChoices[0], keep: 'existing' },
    ])
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
  })

  it('cancels an open import confirmation without calling the store', async () => {
    const state = useStacksStore().repoState(REPO_PATH)
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview: graphiteImportPreviewFixture() }
    const confirm = vi.spyOn(useStacksStore(), 'confirmImport')
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await wrapper.get('[data-ui="stacks.import.cancel"]').trigger('click')

    expect(confirm).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
  })

  it('keeps import cancellation available while confirmation is busy', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview: graphiteImportPreviewFixture() }
    const pending = deferred<boolean>()
    vi.spyOn(store, 'confirmImport').mockReturnValue(pending.promise)
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    const confirming = wrapper.get('[data-ui="stacks.import.confirm"]').trigger('click')
    state.importBusy = true
    await flushPromises()

    expect(wrapper.get('[data-ui="stacks.import.cancel"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="stacks.import.cancel"]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
    pending.resolve(false)
    await confirming
  })

  it('routes import confirmation failures to the message centre once', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    const preview = graphiteImportPreviewFixture()
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    vi.spyOn(store, 'load').mockResolvedValue(undefined)
    mocks.confirmStackImport.mockResolvedValue({
      status: 'error', error: { code: 'ipc', message: IMPORT_FAILURE_MESSAGE },
    })
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    const messageCount = useMessagesStore().items.length

    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await wrapper.get('[data-ui="stacks.import.confirm"]').trigger('click')
    await flushPromises()

    const messages = useMessagesStore().items
    expect(mocks.confirmStackImport).toHaveBeenCalledTimes(1)
    expect(messages).toHaveLength(messageCount + 1)
    expect(messages.at(-1)?.source).toBe(STACK_COPY.importPreviewHeading)
    expect(messages.at(-1)?.severity).toBe('error')
    expect(messages.at(-1)?.text).toBe(IMPORT_FAILURE_MESSAGE)
    expect(wrapper.find('[data-stack-import-error]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(IMPORT_FAILURE_MESSAGE)
    expect(wrapper.text()).not.toContain(messages.at(-1)?.text)
  })


  it('NGG-933 moves review into the centre surface and reports cancellation', async () => {
    const state = useStacksStore().repoState(REPO_PATH)
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview: graphiteImportPreviewFixture() }
    const target = document.createElement('div')
    target.id = 'stack-import-test-target'
    document.body.append(target)
    const wrapper = mount(GcStackImportOffer, {
      props: { repoPath: REPO_PATH, reviewTarget: '#stack-import-test-target' },
    })
    try {
      await wrapper.get('[data-stack-open-import-preview]').trigger('click')
      expect(wrapper.emitted('review')).toEqual([[true]])
      expect(target.querySelector('[data-ui="stacks.import-preview"]')).not.toBeNull()
      expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
      const cancel = target.querySelector<HTMLButtonElement>('[data-ui="stacks.import.cancel"]')
      expect(cancel).not.toBeNull()
      cancel!.click()
      await flushPromises()
      expect(wrapper.emitted('review')).toEqual([[true], [false]])
      expect(target.querySelector('[data-ui="stacks.import-preview"]')).toBeNull()
    } finally {
      wrapper.unmount()
      target.remove()
    }
  })

})
