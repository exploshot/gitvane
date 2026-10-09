import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_DEFAULT_WIDTH_PX, PREVIEW_RESIZE_STEP_PX, PREVIEW_VIEWPORT_THROTTLE_MS } from '@/constants/preview'

const preview = vi.hoisted(() => ({ records: {} as Record<string, unknown>, open: vi.fn(), refresh: vi.fn(), start: vi.fn(), stop: vi.fn(), editDraft: vi.fn(), saveDetectedDraft: vi.fn(), approve: vi.fn(), exportDraft: vi.fn() }))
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
    staleRevision: null, starting: false, stopping: false,
    status: { kind: 'configured', session: { identity: { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: 'pull:1', revision }, generation: 2, phase: 'running', connection: 'connected',
    endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } } }
}

function measuredSurface(): void {
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    left: 50, top: 100, width: 500, height: 300, right: 550, bottom: 400,
  } as DOMRect)
}

describe('GcPreviewPanel', () => {
  it('shows checked-in configuration rejection without offering approval', () => {
    preview.records.review = { status: { kind: 'rejected', reason: 'invalidConfiguration' }, settings: null, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.rejection('invalidConfiguration'))
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
  })

  it('renders a configuration rejection after a session failure', () => {
    preview.records.review = { status: { kind: 'rejected', reason: 'invalidConfiguration' },
      error: PREVIEW_COPY.error, settings: null, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.rejection('invalidConfiguration'))
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
  })

  it('keeps a rejected detected draft editable for correction', async () => {
    const proposal = { capabilities: { browser: true }, image: 'image', toolchain: 'toolchain', projectRoot: '.' }
    preview.records.review = { status: { kind: 'rejected', reason: 'invalidConfiguration' },
      source: 'detected', draftText: '{', settings: { localAuthorization: null, proposal }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.find('[data-ui="preview.draft"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
    await wrapper.get('[data-ui="preview.save-draft"]').trigger('click')
    expect(preview.saveDetectedDraft).toHaveBeenCalledWith(props.tabId)
  })

  it('shows a configuration conflict and keeps approval disabled while the local draft is editable', () => {
    const proposal = { capabilities: { browser: true }, image: 'image', toolchain: 'toolchain', projectRoot: 'web' }
    preview.records.review = { status: { kind: 'conflict' }, source: 'detected',
      draftText: JSON.stringify(proposal, null, 2), draftRevision: 1, savedDraftRevision: 1,
      settings: { localAuthorization: null, proposal: { ...proposal, projectRoot: 'app' } }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.configurationChanged)
    expect(wrapper.find('[data-ui="preview.draft"]').exists()).toBe(true)
    expect(wrapper.find('.preview-meta').text()).not.toContain('app')
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="preview.start"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('shows a detected draft editor and approval as separate actions', async () => {
    const proposal = { capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' }
    preview.records.review = { status: { kind: 'configured', session: null }, source: 'detected',
      identity: { repositoryIdentity: 'directory:1:2' }, draftText: JSON.stringify(proposal, null, 2),
      settings: { localAuthorization: null, proposal },
      staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.text()).toContain(PREVIEW_COPY.sourceDetected)
    expect(wrapper.find('[data-ui="preview.draft"]').exists()).toBe(true)
    await wrapper.get('[data-ui="preview.draft"]').setValue(JSON.stringify({ ...proposal, projectRoot: 'web' }))
    expect(preview.editDraft).toHaveBeenCalledWith(props.tabId, JSON.stringify({ ...proposal, projectRoot: 'web' }))
    await wrapper.get('[data-ui="preview.save-draft"]').trigger('click')
    expect(preview.saveDetectedDraft).toHaveBeenCalledWith(props.tabId)
    expect(preview.approve).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.approve"]').trigger('click')
    expect(preview.approve).toHaveBeenCalledWith(props.tabId)
  })

  it('disables Save while a detected draft save is pending', () => {
    const proposal = { capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' }
    preview.records.review = { status: { kind: 'configured', session: null }, source: 'detected',
      draftText: JSON.stringify(proposal, null, 2), savingDraft: true,
      settings: { localAuthorization: null, proposal }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    const save = wrapper.get('[data-ui="preview.save-draft"]')
    expect(save.attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('keeps approval and execution disabled while detected edits are unsaved', () => {
    preview.records.review = { status: { kind: 'configured', session: null }, source: 'detected',
      identity: { repositoryIdentity: 'directory:1:2' }, draftText: '{"projectRoot":"web"}',
      settings: { localAuthorization: null, proposal: { capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' } },
      staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.start"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('keeps approval disabled for a newer unsaved draft revision', () => {
    const proposal = { capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: 'web' }
    preview.records.review = { status: { kind: 'configured', session: null }, source: 'detected',
      identity: { repositoryIdentity: 'directory:1:2' }, draftText: JSON.stringify(proposal, null, 2),
      draftRevision: 2, savedDraftRevision: 1, settings: { localAuthorization: null, proposal }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('shows local authorization as the next step for an unapproved draft', () => {
    preview.records.review = { status: { kind: 'configured', session: null },
      source: 'file', settings: { localAuthorization: null, proposal: { capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' } },
      staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.authorization)
  })

  it('keeps transient preparation progress out of the panel', () => {
    preview.records.review = { status: { kind: 'loading' }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe('')
  })

  it('shows a typed unavailable state and keeps execution behind the Start action', async () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, status: { kind: 'unavailable', reason: 'repository' }, starting: false, stopping: false }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(preview.start).not.toHaveBeenCalled()
    expect(wrapper.find('iframe').exists()).toBe(false)
    await wrapper.get('[role="separator"]').trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('resize')?.[0]).toEqual([PREVIEW_PANEL_DEFAULT_WIDTH_PX + PREVIEW_RESIZE_STEP_PX])
  })

  it('disables browser execution when the configuration does not support it', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null,
      staleRevision: null, status: { kind: 'configured', session: null }, starting: false, stopping: false,
      settings: { localAuthorization: { proposalSha256: 'digest' }, proposal: { capabilities: { browser: false }, image: 'image', toolchain: 'toolchain', projectRoot: '.' } } }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toBe(PREVIEW_COPY.unsupported)
    expect(wrapper.get('[data-ui="preview.start"]').attributes('disabled')).toBeDefined()
    expect(preview.start).not.toHaveBeenCalled()
  })

  it('shows the exact stale revision and bounded logs', () => {
    const oldRevision = 'b'.repeat(OID_LENGTH)
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: oldRevision, starting: false, stopping: false,
      status: { kind: 'configured', session: { identity: { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1', pullRequestId: 'pull:1', revision: oldRevision },
        generation: 1, phase: 'stopped', failure: null, logs: Array(PREVIEW_LOG_CHAR_LIMIT + 5).fill(65), droppedLogBytes: 5 } } }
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
      staleRevision: null, starting: false, stopping: false,
      status: { kind: 'configured', session: { identity: { revision: REVISION }, generation: 2, phase: 'running', connection: 'connected',
        endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } } }
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect((wrapper.get('input[readonly]').element as HTMLInputElement).value).toBe('http://127.0.0.1:45678')
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.browserUnavailable)
  })

  it('hides a forwarded endpoint after the review revision changes', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, starting: false, stopping: false,
      status: { kind: 'configured', session: { identity: { revision: 'b'.repeat(OID_LENGTH) }, generation: 2, phase: 'running',
        connection: 'connected', endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } } }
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
})
