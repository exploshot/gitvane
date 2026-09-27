import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackImportOffer from '@/components/molecules/GcStackImportOffer.vue'
import { STACK_COPY } from '@/constants/stacks'
import { useStacksStore } from '@/stores/stacks'
import { graphiteImportPreviewFixture, GRAPHITE_TOOL } from '@/tests/support/stackFixtures'

const mockPreviewStackImport = vi.hoisted(() => vi.fn())
vi.mock('@/types/generated/bindings', () => ({ commands: { previewStackImport: mockPreviewStackImport } }))

enableAutoUnmount(afterEach)

const REPO_PATH = '/qa/import-offers'

describe('foreign stack import offer priority', () => {
  beforeEach(() => {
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
})
