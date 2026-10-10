import { reactive } from 'vue'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_DEFAULT_WIDTH_PX, PREVIEW_RESIZE_STEP_PX, PREVIEW_VIEWPORT_THROTTLE_MS } from '@/constants/preview'

const preview = vi.hoisted(() => ({ records: {} as Record<string, unknown>, open: vi.fn(), refresh: vi.fn(), start: vi.fn(), stop: vi.fn() }))
const browser = vi.hoisted(() => ({
    owner: 0,
    nextPreviewWebviewOwner: vi.fn(),
    openPreviewWebview: vi.fn().mockResolvedValue(undefined),
    setPreviewViewport: vi.fn().mockResolvedValue(undefined),
    navigatePreview: vi.fn().mockResolvedValue(undefined),
    closePreviewWebview: vi.fn().mockResolvedValue(undefined),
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

  it('hides stale preview controls, route guidance and error during repository loss, then recovers', async () => {
    runningSession()
    const record = reactive(preview.records.review as { unavailable: string | null; error: string | null })
    preview.records.review = record
    const wrapper = mount(GcPreviewPanel, { props })
    await wrapper.vm.openRoute('/missing')
    expect(wrapper.get('[data-ui="preview.route-unavailable"]').text()).toBe(PREVIEW_COPY.routeUnavailable)
    record.error = 'Earlier failure'
    record.unavailable = 'repository'
    await flushPromises()

    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.unavailableReason('repository'))
    expect(wrapper.find('.preview-meta').exists()).toBe(false)
    expect(wrapper.find('.preview-browser-controls').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.route-unavailable"]').exists()).toBe(false)
    expect(wrapper.find('.preview-logs').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Earlier failure')
    expect(wrapper.findAll('button').some(button => button.text() === PREVIEW_COPY.stop)).toBe(true)

    record.unavailable = null
    record.error = null
    await flushPromises()
    expect(wrapper.find('.preview-browser-controls').exists()).toBe(true)
    expect(wrapper.find('.preview-logs').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.route-unavailable"]').exists()).toBe(false)
  })

  it('offers stop retry for an unconfirmed guest even when its phase is stopped', async () => {
    runningSession()
    const record = preview.records.review as { stopPendingConfirmation?: boolean;
      session: { phase: string; guestRunning?: boolean | null } }
    record.session.phase = 'stopped'
    record.session.guestRunning = null
    record.stopPendingConfirmation = true
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.find('[data-ui="preview.start"]').exists()).toBe(false)
    const stopButton = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.stop)
    expect(stopButton).toBeDefined()
    await stopButton?.trigger('click')
    expect(preview.stop).toHaveBeenCalledWith(props.tabId)
  })

  it('offers stop retry while a rejected start still has an unknown guest', async () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      session: null, staleRevision: null, unavailable: 'session', error: null, loading: false,
      starting: false, stopping: false, startPendingConfirmation: true }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.find('[data-ui="preview.start"]').exists()).toBe(false)
    const stopButton = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.stop)
    expect(stopButton).toBeDefined()
    await stopButton?.trigger('click')
    expect(preview.stop).toHaveBeenCalledWith(props.tabId)
  })

  it('offers stop retry when the opening session lookup was unavailable', async () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      session: null, staleRevision: null, unavailable: 'storage', error: null, loading: false,
      starting: false, stopping: false, unavailableFromSessionLookup: true }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.find('[data-ui="preview.start"]').exists()).toBe(false)
    const stopButton = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.stop)
    expect(stopButton).toBeDefined()
    await stopButton?.trigger('click')
    expect(preview.stop).toHaveBeenCalledWith(props.tabId)
  })

  it('disables browser execution when the configuration does not support it', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, session: null,
      staleRevision: null, unavailable: null, error: null, loading: false, starting: false, stopping: false,
      settings: { localAuthorization: { proposalSha256: 'digest' }, proposal: { capabilities: { browser: false },
        image: 'image', toolchain: 'toolchain', projectRoot: '.', install: { executable: 'npm', args: ['ci'] },
        start: { executable: 'npm', args: ['run'] }, readiness: { port: 3000, route: '/health' }, requirements: [] } } }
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

  it('hides and restores the same webview when comparison sides change', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props: { ...props, browserVisible: true } })
    await flushPromises()
    const opened = browser.openPreviewWebview.mock.calls[0]?.[0]
    expect(opened).toBeDefined()
    await wrapper.setProps({ browserVisible: false })
    await flushPromises()
    const owner = browser.openPreviewWebview.mock.calls[0]?.[1]
    expect(owner).toEqual(expect.any(Number))
    expect(browser.setPreviewViewport).toHaveBeenLastCalledWith(opened, null, owner)
    expect(browser.closePreviewWebview).not.toHaveBeenCalled()
    await wrapper.setProps({ browserVisible: true })
    await flushPromises()
    expect(browser.setPreviewViewport).toHaveBeenLastCalledWith(opened,
      { x: 50, y: 100, width: 500, height: 300 }, owner)
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(1)
    expect(browser.closePreviewWebview).not.toHaveBeenCalled()
  })

  it('drops a late hidden viewport failure after a newer guest generation loads', async () => {
    runningSession()
    preview.records = reactive(preview.records)
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props: { ...props, browserVisible: true } })
    await flushPromises()
    let failHide: ((error: Error) => void) | undefined
    browser.setPreviewViewport.mockReturnValueOnce(new Promise<void>((_resolve, reject) => {
      failHide = reject
    }))
    await wrapper.setProps({ browserVisible: false })
    expect(failHide).toBeDefined()
    const record = preview.records.review as { session: { generation: number } }
    record.session.generation += 1
    await flushPromises()
    failHide?.(new Error('old viewport failed'))
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.browserUnavailable)
  })

  it('keeps a hidden pending preview closed after a late viewport update', async () => {
    runningSession()
    measuredSurface()
    let finishViewport: (() => void) | undefined
    browser.setPreviewViewport.mockImplementationOnce(() => new Promise<void>(resolve => {
      finishViewport = resolve
    }))
    const wrapper = mount(GcPreviewPanel, { props: { ...props, browserVisible: true } })
    await flushPromises()
    expect(finishViewport).toBeDefined()
    await wrapper.setProps({ browserVisible: false })
    finishViewport?.()
    await flushPromises()
    const [sessionId, , owner] = browser.setPreviewViewport.mock.calls[0] as [string, unknown, number]
    expect(browser.setPreviewViewport).toHaveBeenLastCalledWith(sessionId, null, owner)
    expect(browser.openPreviewWebview).not.toHaveBeenCalled()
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

  it('shows an advisory unauthenticated 404 note while keeping navigation available', async () => {
    runningSession()
    measuredSurface()
    browser.navigatePreview.mockResolvedValueOnce('notFoundByProbe')
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`input[aria-label="${PREVIEW_COPY.route}"]`).setValue('/removed')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.route-not-found-by-probe"]').text()).toBe(PREVIEW_COPY.routeNotFoundByProbe('/removed'))
    expect(browser.navigatePreview).toHaveBeenCalledWith(expect.stringContaining(REVISION),
      { route: { path: '/removed' } })
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).trigger('click')
    expect(browser.navigatePreview).toHaveBeenLastCalledWith(expect.stringContaining(REVISION), 'reload')
  })

  it('hides the previous route result as soon as the route input changes', async () => {
    runningSession()
    measuredSurface()
    browser.navigatePreview.mockResolvedValueOnce('notFoundByProbe')
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    const input = wrapper.get(`input[aria-label="${PREVIEW_COPY.route}"]`)
    await input.setValue('/removed')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.route-not-found-by-probe"]').text()).toBe(PREVIEW_COPY.routeNotFoundByProbe('/removed'))
    await input.setValue('/new-route')
    expect(wrapper.find('[data-ui="preview.route-not-found-by-probe"]').exists()).toBe(false)
  })

  it('hides a route result when a new session starts at the same revision', async () => {
    runningSession()
    preview.records = reactive(preview.records)
    measuredSurface()
    browser.navigatePreview.mockResolvedValueOnce('notFoundByProbe')
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`input[aria-label="${PREVIEW_COPY.route}"]`).setValue('/removed')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.route-not-found-by-probe"]').text()).toBe(PREVIEW_COPY.routeNotFoundByProbe('/removed'))
    const current = preview.records.review as { session: { generation: number } }
    current.session.generation += 1
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.route-not-found-by-probe"]').exists()).toBe(false)
  })

  it('keeps navigation available when route existence is unknown', async () => {
    runningSession()
    measuredSurface()
    browser.navigatePreview.mockResolvedValueOnce('unknown')
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`input[aria-label="${PREVIEW_COPY.route}"]`).setValue('/private')
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    await flushPromises()
    expect(browser.navigatePreview).toHaveBeenCalledWith(expect.stringContaining(REVISION),
      { route: { path: '/private' } })
    expect(wrapper.get('[data-ui="preview.route-unknown"]').text()).toBe(PREVIEW_COPY.routeUnknown)
    expect(wrapper.find('[data-ui="preview.route-not-found-by-probe"]').exists()).toBe(false)
  })

  it('discards a late route result after the preview revision changes', async () => {
    runningSession()
    measuredSurface()
    let finish: ((result: string) => void) | undefined
    browser.navigatePreview.mockReturnValueOnce(new Promise<string>(resolve => { finish = resolve }))
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    await wrapper.setProps({ revision: 'b'.repeat(OID_LENGTH) })
    finish?.('notFoundByProbe')
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.route-not-found-by-probe"]').exists()).toBe(false)
  })
})
