import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewComparisonPanel from '@/components/organisms/GcPreviewComparisonPanel.vue'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY } from '@/constants/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { usePreviewStore, type PreviewState } from '@/stores/preview'
import { useToastStore } from '@/stores/toasts'

const api = vi.hoisted(() => ({ stopPreview: vi.fn() }))
vi.mock('@/api/preview', async importOriginal => {
  const actual = await importOriginal<typeof import('@/api/preview')>()
  return { ...actual, stopPreview: api.stopPreview }
})

const BASE = 'a'.repeat(40)
const HEAD = 'b'.repeat(40)
const props = { tabId: 'review', repositoryPath: '/repository', pullRequestId: 'pull:1',
  baseRevision: BASE, headRevision: HEAD }
const baseId = `review:preview:before:${BASE}`
const headId = `review:preview:after:${HEAD}`
const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
  pullRequestId: props.pullRequestId, revision: HEAD }

function previewState(revision: string): PreviewState {
  return {
    key: JSON.stringify([props.repositoryPath, props.pullRequestId, revision]),
    repositoryPath: props.repositoryPath, pullRequestId: props.pullRequestId, revision,
    identity: null, settings: null, source: null, context: null,
    status: { kind: 'configured', session: null }, liveGeneration: null,
    draftText: null, draftRevision: 0, savedDraftRevision: 0, saveSequence: 0,
    savingDraft: false, staleRevision: null, error: null, startError: null,
    sessionLookups: 0, sessionLookupGeneration: 0, unavailableFromSessionLookup: false,
    startBaselineGeneration: null, startPendingConfirmation: false,
    stopPendingConfirmation: false, starting: false, stopping: false,
    cancelRequested: false, queuedOpen: null,
  }
}

function runningHead(): void {
  const store = usePreviewStore()
  store.records[baseId] = previewState(BASE)
  store.records[headId] = { ...previewState(HEAD), identity, liveGeneration: 2,
    status: { kind: 'configured', session: { identity, generation: 2, phase: 'running',
      guestRunning: true, connection: 'disconnected', failure: null, stopReason: null,
      cleanupError: false, snapshotResidue: false, endpoint: null, logs: [],
      droppedLogBytes: 0 } } }
}

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks() })
beforeEach(() => {
  setActivePinia(createPinia())
  api.stopPreview.mockReset()
})

describe('GcPreviewComparisonPanel publication with both panels mounted', () => {
  it('publishes each panel repository failure once in the message centre', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, repositoryPath: null } })
    await flushPromises()

    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(2)
    expect(wrapper.find('[data-ui="preview.before"] [data-ui="preview.panel"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.after"] [data-ui="preview.panel"]').exists()).toBe(true)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(2)
    expect(new Set(messages.map(item => item.key))).toEqual(new Set([
      `preview:repository:${baseId}`, `preview:repository:${headId}`,
    ]))
    expect(messages.every(item => item.text === PREVIEW_COPY.unavailableReason('repository')
      && item.count === 1)).toBe(true)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(wrapper.get('[data-ui="preview.before"]').text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(wrapper.get('[data-ui="preview.after"]').text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
  })

  it('publishes one stop failure from the owning store with both real panels mounted', async () => {
    runningHead()
    const store = usePreviewStore()
    const stop = vi.spyOn(store, 'stop').mockResolvedValue(false)
    const stopComparison = vi.spyOn(store, 'stopComparison')
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(2)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()

    expect(stopComparison).toHaveBeenCalledOnce()
    expect(stop).toHaveBeenCalledWith(headId)
    expect(wrapper.find('[data-ui="preview.retry-stop"]').exists()).toBe(false)
    const messages = useMessagesStore().items
    const failures = useBackgroundTasksStore().failures
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toBe(PREVIEW_COPY.stopRequired)
    expect(messages[0]?.count).toBe(1)
    expect(messages[0]?.action?.label).toBe(PREVIEW_COPY.retryStop)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(PREVIEW_COPY.stopRequired)
    expect(wrapper.get('[data-ui="preview.before"]').text()).not.toContain(PREVIEW_COPY.stopRequired)
    expect(wrapper.get('[data-ui="preview.after"]').text()).not.toContain(PREVIEW_COPY.stopRequired)
    stop.mockResolvedValue(true)
    wrapper.unmount()
    await flushPromises()
  })

  it('publishes a new stop failure after a successful retry with both panels mounted', async () => {
    runningHead()
    const store = usePreviewStore()
    const stop = vi.spyOn(store, 'stop').mockResolvedValue(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(2)
    await store.stopComparison(props.tabId, props.repositoryPath, [headId])
    const notices = () => useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.stopRequired)
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(1)
    await store.stopComparison(props.tabId, props.repositoryPath, [headId])
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(1)
    stop.mockResolvedValueOnce(true)
    await store.stopComparison(props.tabId, props.repositoryPath, [headId])
    expect(notices()).toHaveLength(0)
    await store.stopComparison(props.tabId, props.repositoryPath, [headId])
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(1)
    stop.mockResolvedValue(true)
    wrapper.unmount()
    await flushPromises()
  })

  it('closes after a message retry when a toolbar stop failed first', async () => {
    runningHead()
    const store = usePreviewStore()
    const stop = vi.spyOn(store, 'stop').mockResolvedValue(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await store.stopComparison(props.tabId, props.repositoryPath, [headId])
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()

    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.text === PREVIEW_COPY.stopRequired)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(failures[0]?.action).toBeDefined()
    expect(wrapper.emitted('close')).toBeUndefined()
    const toast = useToastStore().items.find(item => item.key === failures[0]?.key)
    expect(toast?.action).toBeDefined()
    expect(toast?.action?.run).toBe(failures[0]?.action?.run)

    stop.mockResolvedValue(true)
    await messages.act(failures[0]!.id)
    await flushPromises()

    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(messages.items.filter(item => item.text === PREVIEW_COPY.stopRequired)).toHaveLength(0)
    expect(stop).toHaveBeenCalledTimes(3)
  })

  it('publishes only the repository failure when the head stop loses its checkout', async () => {
    runningHead()
    api.stopPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(2)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()

    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
    expect(wrapper.find('[data-ui="preview.retry-stop"]').exists()).toBe(false)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.key).toBe(`preview:repository:${headId}`)
    expect(messages[0]?.text).toBe(PREVIEW_COPY.unavailableReason('repository'))
    expect(messages[0]?.count).toBe(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(wrapper.get('[data-ui="preview.before"]').text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(wrapper.get('[data-ui="preview.after"]').text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    vi.spyOn(usePreviewStore(), 'stop').mockResolvedValue(true)
    wrapper.unmount()
    await flushPromises()
  })

  it('retries a failed stop from the message centre after the comparison unmounts', async () => {
    runningHead()
    const store = usePreviewStore()
    const stop = vi.spyOn(store, 'stop').mockResolvedValue(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()
    const messages = useMessagesStore()
    const failed = messages.items.find(item => item.text === PREVIEW_COPY.stopRequired)
    expect(failed?.action?.label).toBe(PREVIEW_COPY.retryStop)
    wrapper.unmount()
    await flushPromises()
    expect(failed?.action?.disabled?.()).toBe(false)
    stop.mockResolvedValue(true)
    await messages.act(failed!.id)
    expect(stop).toHaveBeenCalledWith(headId)
    expect(messages.items.some(item => item.id === failed?.id)).toBe(false)
    expect(useBackgroundTasksStore().failures.some(item => item.message === PREVIEW_COPY.stopRequired)).toBe(false)
  })
})
