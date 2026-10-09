import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_DEFAULT_WIDTH_PX, PREVIEW_POLL_MS, PREVIEW_RESIZE_STEP_PX, PREVIEW_VIEWPORT_THROTTLE_MS } from '@/constants/preview'

const preview = vi.hoisted(() => ({ records: {} as Record<string, unknown>, open: vi.fn(), refresh: vi.fn(), start: vi.fn(), stop: vi.fn() }))
const browser = vi.hoisted(() => ({
  owner: 0,
  nextPreviewWebviewOwner: vi.fn(),
  openPreviewWebview: vi.fn().mockResolvedValue(undefined),
  setPreviewViewport: vi.fn().mockResolvedValue(undefined),
  navigatePreview: vi.fn().mockResolvedValue(undefined),
  closePreviewWebview: vi.fn().mockResolvedValue(undefined),
  getPreviewAdapter: vi.fn().mockResolvedValue({ status: 'absent', adapterName: null, adapterVersion: null,
    buildMode: null, capabilities: [], instances: [], routeCandidates: [] }),
  focusPreviewInstance: vi.fn().mockResolvedValue(undefined),
}))
vi.mock('@/stores/preview', () => ({ usePreviewStore: () => preview }))
vi.mock('@/api/preview', () => browser)

const OID_LENGTH = 40
const REVISION = 'a'.repeat(OID_LENGTH)
const props = { tabId: 'review', repositoryPath: '/repo', pullRequestId: 'pull:1', revision: REVISION, width: PREVIEW_PANEL_DEFAULT_WIDTH_PX }
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers() })
enableAutoUnmount(afterEach)

beforeEach(() => {
  vi.resetAllMocks()
  browser.owner = 0
  browser.nextPreviewWebviewOwner.mockImplementation(() => ++browser.owner)
  browser.openPreviewWebview.mockResolvedValue(undefined)
  browser.setPreviewViewport.mockResolvedValue(undefined)
  browser.navigatePreview.mockResolvedValue(undefined)
  browser.closePreviewWebview.mockResolvedValue(undefined)
  browser.getPreviewAdapter.mockResolvedValue({ status: 'absent', adapterName: null, adapterVersion: null,
    buildMode: null, capabilities: [], instances: [], routeCandidates: [] })
  browser.focusPreviewInstance.mockResolvedValue(undefined)
  preview.records = {}
})

function runningSession(revision = REVISION): void {
  preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
    staleRevision: null, unavailable: null, error: null, loading: false, starting: false, stopping: false,
    session: { identity: { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: 'pull:1', revision }, generation: 2, phase: 'running', connection: 'connected',
    endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } }
}

function measuredSurface(): void {
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    left: 50, top: 100, width: 500, height: 300, right: 550, bottom: 400,
  } as DOMRect)
}

describe('GcPreviewPanel', () => {
  it('keeps transient preparation progress out of the panel', () => {
    preview.records.review = { loading: true, session: null, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe('')
  })

  it('shows a typed unavailable state and keeps execution behind the Start action', async () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null, session: null,
      staleRevision: null, unavailable: 'repository', error: null, loading: false, starting: false, stopping: false }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(preview.start).not.toHaveBeenCalled()
    expect(wrapper.find('iframe').exists()).toBe(false)
    await wrapper.get('[role="separator"]').trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('resize')?.[0]).toEqual([PREVIEW_PANEL_DEFAULT_WIDTH_PX + PREVIEW_RESIZE_STEP_PX])
  })

  it('disables browser execution when the configuration does not support it', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, session: null,
      staleRevision: null, unavailable: null, error: null, loading: false, starting: false, stopping: false,
      settings: { localAuthorization: { proposalSha256: 'digest' }, proposal: { capabilities: { browser: false }, image: 'image', toolchain: 'toolchain', projectRoot: '.' } } }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.unsupported)
    expect(wrapper.get('[data-ui="preview.start"]').attributes('disabled')).toBeDefined()
    expect(preview.start).not.toHaveBeenCalled()
  })

  it('shows the exact stale revision and bounded logs', () => {
    const oldRevision = 'b'.repeat(OID_LENGTH)
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: oldRevision, unavailable: null, error: null, loading: false, starting: false, stopping: false,
      session: { identity: { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1', pullRequestId: 'pull:1', revision: oldRevision },
        generation: 1, phase: 'stopped', failure: null, logs: Array(PREVIEW_LOG_CHAR_LIMIT + 5).fill(65), droppedLogBytes: 5 } }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.text()).toContain(oldRevision)
    expect(wrapper.text()).toContain(PREVIEW_COPY.stale)
    expect(wrapper.get('pre').text()).toHaveLength(PREVIEW_LOG_CHAR_LIMIT)
  })

  it('restores control to the workspace when Close is chosen', async () => {
    const wrapper = mount(GcPreviewPanel, { props })
    await wrapper.get('button[aria-label="Close preview"]').trigger('click')
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('shows the forwarded endpoint while the embedded browser is unavailable', async () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, unavailable: null, error: null, loading: false, starting: false, stopping: false,
      session: { identity: { revision: REVISION }, generation: 2, phase: 'running', connection: 'connected',
        endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } }
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect((wrapper.get('input[readonly]').element as HTMLInputElement).value).toBe('http://127.0.0.1:45678')
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.browserUnavailable)
  })

  it('hides a forwarded endpoint after the review revision changes', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, unavailable: null, error: null, loading: false, starting: false, stopping: false,
      session: { identity: { revision: 'b'.repeat(OID_LENGTH) }, generation: 2, phase: 'running',
        connection: 'connected', endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } }
    const wrapper = mount(GcPreviewPanel, { props })
    expect((wrapper.get('input[readonly]').element as HTMLInputElement).value).toBe(PREVIEW_COPY.browserUnavailable)
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.endpointUnavailable)
  })

  it('opens the child at measured panel bounds and wires browser navigation', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(browser.setPreviewViewport).toHaveBeenCalledWith(expect.any(String),
      { x: 50, y: 100, width: 500, height: 300 }, expect.any(Number))
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(1)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.back}"]`).trigger('click')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.forward}"]`).trigger('click')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).trigger('click')
    expect(browser.navigatePreview.mock.calls.map(call => call[1])).toEqual(['back', 'forward', 'reload'])
    wrapper.unmount()
    expect(browser.closePreviewWebview).toHaveBeenCalledTimes(1)
  })

  it('closes the child before returning focus to the workspace', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    let finishClose: (() => void) | undefined
    browser.closePreviewWebview.mockImplementationOnce(() => new Promise<void>((resolve) => {
      finishClose = () => resolve()
    }))
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    expect(browser.closePreviewWebview).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('close')).toBeUndefined()
    expect(finishClose).toBeDefined()
    finishClose?.()
    await flushPromises()
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('keeps the reopened panel owned when an unmounted attach finishes late', async () => {
    runningSession()
    measuredSurface()
    let finishFirstOpen: (() => void) | undefined
    browser.openPreviewWebview.mockImplementationOnce(() => new Promise<void>((resolve) => {
      finishFirstOpen = resolve
    }))
    const first = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(1)
    const [sessionId, staleOwner] = browser.openPreviewWebview.mock.calls[0] as [string, number]
    first.unmount()
    const reopened = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
    const [reopenedSessionId, currentOwner] = browser.openPreviewWebview.mock.calls[1] as [string, number]
    expect(reopenedSessionId).toBe(sessionId)
    expect(currentOwner).toBeGreaterThan(staleOwner)
    expect(browser.setPreviewViewport).toHaveBeenLastCalledWith(sessionId,
      { x: 50, y: 100, width: 500, height: 300 }, currentOwner)
    expect(finishFirstOpen).toBeDefined()
    finishFirstOpen?.()
    await flushPromises()
    expect(browser.closePreviewWebview).toHaveBeenLastCalledWith(sessionId, staleOwner)
    expect(reopened.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.browserUnavailable)
  })

  it('closes the child when the review revision changes', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    const opened = browser.openPreviewWebview.mock.calls[0]?.[0]
    await wrapper.setProps({ revision: 'b'.repeat(OID_LENGTH) })
    await flushPromises()
    expect(browser.closePreviewWebview).toHaveBeenCalledWith(opened, expect.any(Number))
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeDefined()
  })

  it('repositions the child to the selected mobile viewport', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get('select').setValue('mobile')
    await new Promise(resolve => setTimeout(resolve, PREVIEW_VIEWPORT_THROTTLE_MS + 1))
    expect(browser.setPreviewViewport).toHaveBeenLastCalledWith(expect.any(String),
      { x: 105, y: 100, width: 390, height: 300 }, expect.any(Number))
  })

  it('opens the child after the panel gains measurable bounds', async () => {
    runningSession()
    let resized: ResizeObserverCallback | undefined
    vi.stubGlobal('ResizeObserver', class {
      constructor(callback: ResizeObserverCallback) { resized = callback }
      observe(): void {}
      disconnect(): void {}
    })
    let width = 0
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(() => ({
      left: 50, top: 100, width, height: 300, right: 50 + width, bottom: 400,
    } as DOMRect))
    mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(browser.openPreviewWebview).not.toHaveBeenCalled()
    width = 500
    expect(resized).toBeDefined()
    resized?.([], {} as ResizeObserver)
    resized?.([], {} as ResizeObserver)
    await new Promise(resolve => setTimeout(resolve, PREVIEW_VIEWPORT_THROTTLE_MS + 1))
    await flushPromises()
    expect(browser.setPreviewViewport).toHaveBeenCalledTimes(1)
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(1)
  })

  it('shows browser unavailability when the child cannot open', async () => {
    runningSession()
    measuredSurface()
    browser.openPreviewWebview.mockRejectedValueOnce(new Error('unavailable'))
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.browserUnavailable)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeDefined()
    expect(preview.refresh).toHaveBeenCalledWith(props.tabId)
  })

  it('keeps manual navigation available when the adapter is absent', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterAbsent)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).trigger('click')
    expect(browser.navigatePreview).toHaveBeenCalledWith(expect.any(String), 'reload')
  })

  it('keeps manual navigation available when the adapter errors', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'error', adapterName: null,
      adapterVersion: null, buildMode: null, capabilities: [], instances: [], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterError)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.back}"]`).trigger('click')
    expect(browser.navigatePreview).toHaveBeenCalledWith(expect.any(String), 'back')
  })

  it('keeps a newer unavailable adapter result when an older poll resolves later', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    let finishOlder: ((value: unknown) => void) | undefined
    browser.getPreviewAdapter.mockImplementationOnce(() => new Promise(resolve => { finishOlder = resolve }))
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'unavailable', adapterName: null,
      adapterVersion: null, buildMode: null, capabilities: [], instances: [], routeCandidates: [] })
    vi.advanceTimersByTime(PREVIEW_POLL_MS)
    expect(browser.getPreviewAdapter).toHaveBeenCalledTimes(2)
    vi.advanceTimersByTime(PREVIEW_POLL_MS)
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterUnavailable)
    expect(finishOlder).toBeDefined()
    finishOlder?.({ status: 'available', adapterName: 'older-adapter', adapterVersion: '1.0',
      buildMode: 'developmentClient', capabilities: ['sourceMapping'], instances: [], routeCandidates: [] })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterUnavailable)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain('older-adapter')
  })

  it('shows mapped mounted instances and focuses a selected instance', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'test-adapter',
      adapterVersion: '1.0', buildMode: 'developmentSsrHydrated', capabilities: ['sourceMapping', 'focus', 'routes'],
      instances: [{ instanceId: 'first', source: { path: 'src/App.vue', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }],
      routeCandidates: [{ route: '/account', source: null }] })
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('src/App.vue:3:2')
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterSsr)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterRoutesHint)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('/account')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.adapterFocus}: first"]`).trigger('click')
    expect(browser.focusPreviewInstance).toHaveBeenCalledWith(expect.any(String), 'first')
  })

  it('limits Svelte mappings to changed revision files and reports absent page instances', async () => {
    runningSession()
    measuredSurface()
    const record = preview.records.review as { settings: unknown }
    record.settings = { proposal: { projectRoot: 'web' } }
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [
        { instanceId: 'changed', source: { path: 'src/Item.svelte', line: 3, column: 2,
          evidence: 'compilerSourceMap' }, rootId: null },
        { instanceId: 'unchanged', source: { path: 'src/Other.svelte', line: 3, column: 2,
          evidence: 'compilerSourceMap' }, rootId: null },
      ], routeCandidates: [] })
    const changedSourcePaths = ['web/src/Item.svelte', 'web/src/Server.svelte']
    expect(changedSourcePaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedSourcePaths } })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('src/Item.svelte:3:2')
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain('src/Other.svelte')
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterSourceNotReported('web/src/Server.svelte'))
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.adapterFocus}: changed"]`).trigger('click')
    expect(browser.focusPreviewInstance).toHaveBeenCalledWith(expect.any(String), 'changed')
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: unchanged"]`).exists()).toBe(false)
  })

  it('preserves manual navigation when the changed-file set is incomplete', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'unknown', source: { path: 'src/Item.svelte', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterChangedFilesUnavailable)
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: unknown"]`).exists()).toBe(false)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
  })

  it('reports rendered instances on another route without claiming the adapter is empty', async () => {
    runningSession()
    measuredSurface()
    const record = preview.records.review as { settings: unknown }
    record.settings = { proposal: { projectRoot: 'web' } }
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'other-route', source: { path: 'src/Other.svelte', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const changedSourcePaths = ['web/src/Item.svelte']
    expect(changedSourcePaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedSourcePaths } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    expect(adapter.text()).toContain(PREVIEW_COPY.adapterNoChangedInstances)
    expect(adapter.text()).not.toContain(PREVIEW_COPY.adapterEmpty)
    expect(adapter.text()).not.toContain('src/Other.svelte')
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: other-route"]`).exists()).toBe(false)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
  })

  it('does not claim source metadata is unavailable for changed files on another route', async () => {
    runningSession()
    measuredSurface()
    const record = preview.records.review as { settings: unknown }
    record.settings = { proposal: { projectRoot: 'web' } }
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'other-route', source: { path: 'src/Other.svelte', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const changedSourcePaths = ['web/src/Item.svelte', 'web/src/Server.svelte']
    expect(changedSourcePaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedSourcePaths } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    for (const path of changedSourcePaths) {
      expect(adapter.text()).toContain(PREVIEW_COPY.adapterSourceNotReported(path))
    }
    expect(adapter.text()).not.toContain('mounted source metadata is unavailable')
    expect(adapter.text()).toContain(PREVIEW_COPY.adapterNoChangedInstances)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
  })

  it('reports unavailable mapping when the Svelte project root is missing', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'unknown', source: { path: 'src/Item.svelte', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const changedPath = 'web/src/Item.svelte'
    const changedSourcePaths = [changedPath]
    expect(changedSourcePaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedSourcePaths } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    expect(adapter.text()).toContain(PREVIEW_COPY.adapterUnavailable)
    expect(adapter.text()).not.toContain(PREVIEW_COPY.adapterNoChangedInstances)
    expect(adapter.text()).not.toContain(PREVIEW_COPY.adapterSourceNotReported(changedPath))
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: unknown"]`).exists()).toBe(false)
  })

  it('clears mapped instances and focus when the child viewport fails', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'test-adapter',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'first', source: { path: 'src/App.vue', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('src/App.vue:3:2')
    browser.setPreviewViewport.mockRejectedValueOnce(new Error('child unavailable'))
    await wrapper.get('select').setValue('mobile')
    await new Promise(resolve => setTimeout(resolve, PREVIEW_VIEWPORT_THROTTLE_MS + 1))
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterUnavailable)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain('src/App.vue:3:2')
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: first"]`).exists()).toBe(false)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeDefined()
    expect(browser.closePreviewWebview).toHaveBeenCalledTimes(1)
  })

  it('shows unsupported production mode and does not offer focus', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'unsupported', adapterName: 'test-adapter',
      adapterVersion: '1.0', buildMode: 'productionNoMetadata', capabilities: [],
      instances: [], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterUnsupported)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterProduction)
    expect(wrapper.find(`button[aria-label^="${PREVIEW_COPY.adapterFocus}"]`).exists()).toBe(false)
  })
})
