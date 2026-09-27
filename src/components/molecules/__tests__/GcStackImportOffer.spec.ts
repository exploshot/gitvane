import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackImportOffer from '@/components/molecules/GcStackImportOffer.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import type { ForeignStackProbeResult } from '@/composables/useStackPlan'
import { STACK_COPY } from '@/constants/stacks'
import { ipcForeignStackSource, useStacksStore } from '@/stores/stacks'
import { diamondStackFixture, graphiteImportPreviewFixture, GRAPHITE_TOOL, partiallyRetainedImportPreviewFixture } from '@/tests/support/stackFixtures'
import type { IpcError } from '@/types/generated/bindings'

const mockPreviewStackImport = vi.hoisted(() => vi.fn())
vi.mock('@/types/generated/bindings', () => ({ commands: { previewStackImport: mockPreviewStackImport } }))

enableAutoUnmount(afterEach)

const REPO_PATH = '/qa/import-offers'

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
    mockPreviewStackImport.mockReset()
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
    mockPreviewStackImport.mockImplementation(async (_path: string, tool: string) => ({
      status: 'ok', data: tool === GRAPHITE_TOOL ? preview : null,
    }))
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    expect(wrapper.get('[data-ui="stacks.import-handoff"]').text()).toContain(STACK_COPY.importHandoff('gh-stack'))
    expect(wrapper.get('[data-stack-import-detection-error]').text()).toContain(STACK_COPY.importDetectionFailed)
    expect(wrapper.get('[data-stack-import-detection-error]').text()).toContain('detection unavailable')
    expect(wrapper.find('[data-stack-import-error]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-confirm-import]').exists()).toBe(false)
    await wrapper.get('[data-stack-retry-import-detection]').trigger('click')
    await flushPromises()

    expect(mockPreviewStackImport).toHaveBeenCalledTimes(3)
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
        expect(wrapper.find('[data-stack-import-detection-error]').exists()).toBe(latestResult === 'error')
        if (latestResult === 'error') {
          expect(wrapper.get('[data-stack-import-detection-error]').text()).toContain(latestError.message)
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
    const detect = vi.spyOn(ipcForeignStackSource, 'detect')
      .mockReturnValueOnce(older.promise)
      .mockReturnValueOnce(newer.promise)
      .mockResolvedValueOnce([])
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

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
    newer.reject({ code: 'ipc', message: 'latest failure' })
    await latestScan
    await flushPromises()

    expect(state.importDetectionBusy).toBe(false)
    expect(state.importDetectionError?.message).toBe('latest failure')
    expect(wrapper.get<HTMLButtonElement>('[data-stack-retry-import-detection]').element.disabled).toBe(false)
  })

  it.each(['rejected', 'error', 'malformed'] as const)(
    'NGG-914 offers a later tool alongside an earlier %s probe failure',
    async (failureKind) => {
      const store = useStacksStore()
      const state = store.repoState(REPO_PATH)
      const preview = graphiteImportPreviewFixture()
      expect(preview.stacks.length).toBeGreaterThan(0)
      const failure = { code: 'ipc', message: 'first tool unavailable' }
      mockPreviewStackImport.mockImplementation(async (_path: string, tool: string) => {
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

      await store.detectImportable(REPO_PATH)
      await flushPromises()

      expect(mockPreviewStackImport.mock.calls).toEqual([
        [REPO_PATH, 'ghStack'], [REPO_PATH, GRAPHITE_TOOL], [REPO_PATH, 'gitButler'],
      ])
      expect(state.importDetection).toEqual({ kind: 'importable', tool: GRAPHITE_TOOL, preview })
      expect(wrapper.get('[data-stack-import-detection-error]').text()).toContain(
        failureKind === 'malformed' ? STACK_COPY.ipcFailed : failure.message,
      )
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
    expect(wrapper.findAll('[data-stack-import-unimportable]')).toHaveLength(preview.unimportable.length)
    expect(wrapper.get('[data-stack-import-unowned]').findAll('[data-stack-import-unimportable]')
      .map((item) => item.attributes('data-stack-import-unimportable')))
      .toEqual(unowned.map((item) => item.branchName))
    expect(wrapper.get(`[data-stack-edge-child="${excludedChild.branchName}"]`)
      .attributes('data-stack-edge-parent')).toBe(excludedChild.parentBranch)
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
    await wrapper.get('[data-stack-import-membership-option="feature/a:existing"]').setValue(true)
    await wrapper.get('[data-stack-confirm-import]').trigger('click')
    await flushPromises()

    expect(confirm).toHaveBeenCalledTimes(1)
    expect(confirm).toHaveBeenCalledWith(REPO_PATH, preview, GRAPHITE_TOOL, [
      { ...preview.membershipChoices[0], keep: 'existing' },
    ])
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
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
      const cancel = target.querySelector<HTMLButtonElement>('[data-stack-cancel-import-preview]')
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
