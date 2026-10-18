import { reactive } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_DEFAULT_WIDTH_PX, PREVIEW_POLL_MS, PREVIEW_RESIZE_STEP_PX, PREVIEW_VIEWPORT_THROTTLE_MS } from '@/constants/preview'
import { useMessagesStore } from '@/stores/messages'

const preview = vi.hoisted(() => ({ records: {} as Record<string, unknown>, open: vi.fn(), refresh: vi.fn(), start: vi.fn(), stop: vi.fn(), editDraft: vi.fn(), saveDetectedDraft: vi.fn(), approve: vi.fn(), exportDraft: vi.fn(), navigatePanelRoute: vi.fn(), readPanelAdapter: vi.fn() }))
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
vi.mock('@/stores/preview', async importOriginal => {
  const actual = await importOriginal<typeof import('@/stores/preview')>()
  return { ...actual, usePreviewStore: () => {
    const owner = actual.usePreviewStore()
    return { ...owner, ...preview,
      navigatePanelRoute: (...args: Parameters<typeof owner.navigatePanelRoute>) => {
        preview.navigatePanelRoute(...args)
        return owner.navigatePanelRoute(...args)
      },
      readPanelAdapter: (...args: Parameters<typeof owner.readPanelAdapter>) => {
        preview.readPanelAdapter(...args)
        return owner.readPanelAdapter(...args)
      },
    }
  } }
})
vi.mock('@/api/preview', () => browser)

const OID_LENGTH = 40
const REVISION = 'a'.repeat(OID_LENGTH)
const proposalExecution = { install: { executable: 'npm', args: ['ci'] },
  start: { executable: 'npm', args: ['run', 'dev'] }, readiness: { port: 3000, route: '/' }, requirements: [] }
const props = { tabId: 'review', repositoryPath: '/repo', pullRequestId: 'pull:1', revision: REVISION,
  width: PREVIEW_PANEL_DEFAULT_WIDTH_PX, changedPaths: ['src/App.vue'], changedPathsComplete: true }
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers() })
enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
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
  it('reports a selected component absent from this revision using PR file evidence', async () => {
    const wrapper = mount(GcPreviewPanel, { props: { ...props,
      selectedPath: 'src/New.vue', selectedSourceAbsent: true } })
    expect(wrapper.find('[data-ui="preview.source-absent"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.sourceAbsentAtRevision('src/New.vue'))).toMatchObject([
      { identity: { kind: 'preview', subject: JSON.stringify([props.tabId, 'source:src/New.vue']) } },
    ])
    await wrapper.setProps({ selectedSourceAbsent: false })
    expect(wrapper.find('[data-ui="preview.source-absent"]').exists()).toBe(false)
    await wrapper.setProps({ selectedSourceAbsent: true, selectedPath: null })
    expect(wrapper.find('[data-ui="preview.source-absent"]').exists()).toBe(false)
  })

  it('shows checked-in configuration rejection without offering approval', () => {
    preview.records.review = { status: { kind: 'rejected', reason: 'invalidConfiguration' }, settings: null, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.rejection('invalidConfiguration'))
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
  })

  it('renders a configuration rejection after a session failure', () => {
    preview.records.review = { status: { kind: 'rejected', reason: 'invalidConfiguration' },
      error: PREVIEW_COPY.error, settings: null, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.rejection('invalidConfiguration'))
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
  })

  it('keeps a rejected detected draft editable for correction', async () => {
    const proposal = { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'toolchain', projectRoot: '.' }
    preview.records.review = { status: { kind: 'rejected', reason: 'invalidConfiguration' },
      source: 'detected', draftText: '{', settings: { localAuthorization: null, proposal }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.find('[data-ui="preview.draft"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
    await wrapper.get('[data-ui="preview.save-draft"]').trigger('click')
    expect(preview.saveDetectedDraft).toHaveBeenCalledWith(props.tabId)
  })

  it('shows a configuration conflict and keeps approval disabled while the local draft is editable', () => {
    const proposal = { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'toolchain', projectRoot: 'web' }
    preview.records.review = { status: { kind: 'conflict' }, source: 'detected',
      draftText: JSON.stringify(proposal, null, 2), draftRevision: 1, savedDraftRevision: 1,
      settings: { localAuthorization: null, proposal: { ...proposal, projectRoot: 'app' } }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.configurationChanged)
    expect(wrapper.find('[data-ui="preview.draft"]').exists()).toBe(true)
    expect(wrapper.find('.preview-meta').text()).not.toContain('app')
    expect(wrapper.find('[data-ui="preview.approve"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="preview.start"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('shows a detected draft editor and approval as separate actions', async () => {
    const proposal = { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' }
    preview.records.review = reactive({ status: { kind: 'configured', session: null }, source: 'detected',
      identity: { repositoryIdentity: 'directory:1:2' }, draftText: JSON.stringify(proposal, null, 2),
      draftRevision: 0, savedDraftRevision: 0,
      settings: { localAuthorization: null, proposal },
      staleRevision: null })
    preview.editDraft.mockImplementation((_id: string, text: string) => {
      const state = preview.records.review as { draftText: string; draftRevision: number }
      state.draftText = text
      state.draftRevision += 1
    })
    preview.saveDetectedDraft.mockImplementation(() => {
      const state = preview.records.review as { draftText: string; draftRevision: number; savedDraftRevision: number;
        settings: { proposal: typeof proposal } }
      state.settings.proposal = { ...proposal, projectRoot: 'web' }
      state.draftText = JSON.stringify(state.settings.proposal, null, 2)
      state.savedDraftRevision = state.draftRevision
    })
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.text()).toContain(PREVIEW_COPY.sourceDetected)
    expect(wrapper.find('[data-ui="preview.draft"]').exists()).toBe(true)
    await wrapper.get('[data-ui="preview.draft"]').setValue(JSON.stringify({ ...proposal, projectRoot: 'web' }))
    expect(preview.editDraft).toHaveBeenCalledWith(props.tabId, JSON.stringify({ ...proposal, projectRoot: 'web' }))
    await wrapper.get('[data-ui="preview.save-draft"]').trigger('click')
    expect(preview.saveDetectedDraft).toHaveBeenCalledWith(props.tabId)
    expect(preview.approve).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="preview.approve"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="preview.approve"]').trigger('click')
    expect(preview.approve).toHaveBeenCalledWith(props.tabId)
  })

  it('disables Save while a detected draft save is pending', () => {
    const proposal = { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' }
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
      settings: { localAuthorization: null, proposal: { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' } },
      staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.start"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('keeps approval disabled for a newer unsaved draft revision', () => {
    const proposal = { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: 'web' }
    preview.records.review = { status: { kind: 'configured', session: null }, source: 'detected',
      identity: { repositoryIdentity: 'directory:1:2' }, draftText: JSON.stringify(proposal, null, 2),
      draftRevision: 2, savedDraftRevision: 1, settings: { localAuthorization: null, proposal }, staleRevision: null }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="preview.export-draft"]').attributes('disabled')).toBeDefined()
  })

  it('shows local authorization as the next step for an unapproved draft', () => {
    preview.records.review = { status: { kind: 'configured', session: null },
      source: 'file', settings: { localAuthorization: null, proposal: { ...proposalExecution, capabilities: { browser: true }, image: 'image', toolchain: 'node', projectRoot: '.' } },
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
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(preview.start).not.toHaveBeenCalled()
    expect(wrapper.find('iframe').exists()).toBe(false)
    await wrapper.get('[role="separator"]').trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('resize')?.[0]).toEqual([PREVIEW_PANEL_DEFAULT_WIDTH_PX + PREVIEW_RESIZE_STEP_PX])
  })

  it('keeps Stop available while a repository-lost guest still needs cleanup', async () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      liveGeneration: 2, staleRevision: null, status: { kind: 'unavailable', reason: 'repository' },
      starting: false, stopping: false }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    const stop = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.stop)
    expect(stop).toBeDefined()
    await stop?.trigger('click')
    expect(preview.stop).toHaveBeenCalledWith(props.tabId)
  })

  it('hides stale preview details and route guidance during repository loss', async () => {
    runningSession()
    const record = reactive(preview.records.review as { status: { kind: string; reason?: string }; error: string | null })
    preview.records.review = record
    const wrapper = mount(GcPreviewPanel, { props })
    await wrapper.vm.openRoute('/missing')
    record.error = 'Earlier failure'
    record.status = { kind: 'unavailable', reason: 'repository' }
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(wrapper.find('.preview-meta').exists()).toBe(false)
    expect(wrapper.find('.preview-browser-controls').exists()).toBe(false)
    expect(wrapper.find('.preview-logs').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.route-unavailable"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Earlier failure')
  })

  it('offers Stop while a rejected start has an unconfirmed guest', async () => {
    preview.records.review = { status: { kind: 'unavailable', reason: 'session' }, startPendingConfirmation: true,
      revision: REVISION, settings: null, staleRevision: null, starting: false, stopping: false }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.find('[data-ui="preview.start"]').exists()).toBe(false)
    await wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.stop)?.trigger('click')
    expect(preview.stop).toHaveBeenCalledWith(props.tabId)
  })

  it('explains preview capacity when no VM slot is available', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, status: { kind: 'unavailable', reason: 'capacity' }, error: null, starting: false, stopping: false }
    const wrapper = mount(GcPreviewPanel, { props })
    expect(wrapper.get('[data-ui="preview.surface"]').text()).toContain(PREVIEW_COPY.capacity)
    expect(preview.start).not.toHaveBeenCalled()
  })

  it('disables browser execution when the configuration does not support it', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null,
      staleRevision: null, status: { kind: 'configured', session: null }, starting: false, stopping: false,
      settings: { localAuthorization: { proposalSha256: 'digest' }, proposal: { capabilities: { browser: false }, image: 'image', toolchain: 'toolchain', projectRoot: '.', install: { executable: 'npm', args: ['ci'] }, start: { executable: 'npm', args: ['run'] }, readiness: { port: 3000, route: '/health' }, requirements: [] } } }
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
    expect(wrapper.text()).not.toContain(PREVIEW_COPY.stale)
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
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.browserUnavailable)
  })

  it('hides a forwarded endpoint after the review revision changes', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, starting: false, stopping: false,
      status: { kind: 'configured', session: { identity: { revision: 'b'.repeat(OID_LENGTH) }, generation: 2, phase: 'running',
        connection: 'connected', endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } } }
    const wrapper = mount(GcPreviewPanel, { props })
    expect((wrapper.get('input[readonly]').element as HTMLInputElement).value).toBe(PREVIEW_COPY.browserUnavailable)
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.endpointUnavailable)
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

  it.each(['unmount', 'close'] as const)('discards a late browser-open failure after panel %s', async action => {
    runningSession()
    measuredSurface()
    let rejectOpen: ((reason: Error) => void) | undefined
    browser.openPreviewWebview.mockImplementationOnce(() => new Promise<void>((_resolve, reject) => {
      rejectOpen = reject
    }))
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(1)
    expect(rejectOpen).toBeDefined()
    if (action === 'unmount') wrapper.unmount()
    else await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    rejectOpen?.(new Error('browser open failed'))
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.browserUnavailable)).toHaveLength(0)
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
    const owner = browser.openPreviewWebview.mock.calls[0]?.[1]
    expect(owner).toBeDefined()
    await wrapper.setProps({ browserVisible: false })
    await flushPromises()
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
    const record = preview.records.review as { status: { kind: 'configured'; session: { generation: number } } }
    record.status.session.generation += 1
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
    expect(wrapper.get('[data-ui="preview.surface"]').text()).not.toContain(PREVIEW_COPY.browserUnavailable)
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
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.routeNotFoundByProbe('/removed'))).toMatchObject([
      { identity: { kind: 'preview', subject: JSON.stringify([props.tabId, 'route:/removed']) } },
    ])
    expect(browser.navigatePreview).toHaveBeenCalledWith(expect.stringContaining(REVISION),
      { route: { path: '/removed' } })
    expect(preview.navigatePanelRoute).toHaveBeenCalledOnce()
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
    expect(useMessagesStore().items.some(item => item.text === PREVIEW_COPY.routeNotFoundByProbe('/removed'))).toBe(true)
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
    expect(useMessagesStore().items.some(item => item.text === PREVIEW_COPY.routeNotFoundByProbe('/removed'))).toBe(true)
    const current = preview.records.review as { status: { kind: 'configured'; session: { generation: number } } }
    current.status.session.generation += 1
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
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.routeUnknown)).toMatchObject([
      { identity: { kind: 'preview', subject: JSON.stringify([props.tabId, 'route:/private']) } },
    ])
    expect(wrapper.find('[data-ui="preview.route-not-found-by-probe"]').exists()).toBe(false)
  })

  it('publishes a new route failure after a successful probe while the earlier message remains', async () => {
    runningSession()
    measuredSurface()
    browser.navigatePreview.mockResolvedValueOnce('notFoundByProbe')
      .mockResolvedValueOnce('notFoundByProbe').mockResolvedValueOnce('available')
      .mockResolvedValueOnce('notFoundByProbe')
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`input[aria-label="${PREVIEW_COPY.route}"]`).setValue('/removed')
    const open = () => wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    const notices = () => useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.routeNotFoundByProbe('/removed'))
    await open()
    await flushPromises()
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(1)
    await open()
    await flushPromises()
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(1)
    await open()
    await flushPromises()
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(1)
    await open()
    await flushPromises()
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.count).toBe(2)
  })

  it('discards a late route result after the preview revision changes', async () => {
    runningSession()
    measuredSurface()
    let finish: ((result: string) => void) | undefined
    browser.navigatePreview.mockReturnValueOnce(new Promise<string>(resolve => { finish = resolve }))
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    expect(preview.navigatePanelRoute).toHaveBeenCalledOnce()
    expect(finish).toBeDefined()
    await wrapper.setProps({ revision: 'b'.repeat(OID_LENGTH) })
    finish?.('notFoundByProbe')
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.routeNotFoundByProbe('/'))).toHaveLength(0)
    expect(preview.refresh).not.toHaveBeenCalled()
  })

  it.each(['unmount', 'close'] as const)('discards a late route result after panel %s', async action => {
    runningSession()
    measuredSurface()
    let finish: ((result: string) => void) | undefined
    browser.navigatePreview.mockReturnValueOnce(new Promise<string>(resolve => { finish = resolve }))
    const wrapper = mount(GcPreviewPanel, { props })
    await flushPromises()
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.openRoute}"]`).trigger('click')
    expect(preview.navigatePanelRoute).toHaveBeenCalledOnce()
    expect(finish).toBeDefined()
    if (action === 'unmount') wrapper.unmount()
    else await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    finish?.('notFoundByProbe')
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.routeNotFoundByProbe('/'))).toHaveLength(0)
    expect(preview.refresh).not.toHaveBeenCalled()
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
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain(PREVIEW_COPY.adapterError)
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.adapterError)).toMatchObject([
      { identity: { kind: 'preview', subject: JSON.stringify([props.tabId, 'adapter']) } },
    ])
    expect(preview.readPanelAdapter).toHaveBeenCalledOnce()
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
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain(PREVIEW_COPY.adapterUnavailable)
    expect(finishOlder).toBeDefined()
    finishOlder?.({ status: 'available', adapterName: 'older-adapter', adapterVersion: '1.0',
      buildMode: 'developmentClient', capabilities: ['sourceMapping'], instances: [], routeCandidates: [] })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain(PREVIEW_COPY.adapterUnavailable)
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

  it('scopes React instances to the selected changed file and preserves manual preview for server-only files', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValue({ status: 'available', adapterName: 'react',
      adapterVersion: '19.1.1', buildMode: 'developmentSsrHydrated', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'react:1', source: { path: 'src/Counter.jsx', line: 5, column: 10,
        evidence: 'runtimeComponent' }, rootId: 'root:1' }], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props: { ...props,
      changedPaths: ['src/Counter.jsx', 'app/server/page.jsx'], selectedPath: 'src/Counter.jsx' } })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledWith(expect.any(String), expect.any(Number),
      ['src/Counter.jsx', 'app/server/page.jsx'])
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('src/Counter.jsx:5:10')
    await wrapper.setProps({ selectedPath: 'app/server/page.jsx' })
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterSourceUnsupported)
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: react:1"]`).exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.surface"]').exists()).toBe(true)
  })

  it('refreshes the mounted source manifest when PR pagination adds a changed file', async () => {
    runningSession()
    measuredSurface()
    const source = { instanceId: 'react:2', source: { path: 'src/Later.jsx', line: 7, column: 3,
      evidence: 'runtimeComponent' }, rootId: 'root:1' }
    browser.getPreviewAdapter.mockImplementation(() => Promise.resolve({ status: 'available', adapterName: 'react',
      adapterVersion: '19.1.1', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: browser.openPreviewWebview.mock.calls.length > 1 ? [source] : [], routeCandidates: [] }))
    const wrapper = mount(GcPreviewPanel, { props: { ...props,
      changedPaths: ['src/First.jsx'], selectedPath: 'src/Later.jsx' } })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterSourceUnsupported)
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Later.jsx'] })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
    expect(browser.openPreviewWebview).toHaveBeenLastCalledWith(expect.any(String), expect.any(Number),
      ['src/First.jsx', 'src/Later.jsx'])
    expect(browser.closePreviewWebview).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('src/Later.jsx:7:3')
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Later.jsx'] })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
  })

  it('applies the latest paginated manifest after an earlier update completes', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths: ['src/First.jsx'] } })
    await flushPromises()
    let finishEarlier: (() => void) | undefined
    browser.openPreviewWebview.mockImplementationOnce(() => new Promise<void>(resolve => { finishEarlier = resolve }))
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Second.jsx'] })
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Second.jsx', 'src/Third.jsx'] })
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
    expect(finishEarlier).toBeDefined()
    finishEarlier?.()
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(3)
    expect(browser.openPreviewWebview).toHaveBeenLastCalledWith(expect.any(String), expect.any(Number),
      ['src/First.jsx', 'src/Second.jsx', 'src/Third.jsx'])
  })

  it('recovers a newer manifest after an unavailable earlier update', async () => {
    runningSession()
    measuredSurface()
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths: ['src/First.jsx'] } })
    await flushPromises()
    let rejectEarlier: (() => void) | undefined
    browser.openPreviewWebview.mockImplementationOnce(() => new Promise<void>((_resolve, reject) => {
      rejectEarlier = () => reject(new Error('source unavailable'))
    }))
    browser.getPreviewAdapter.mockResolvedValue({ status: 'unavailable', adapterName: null,
      adapterVersion: null, buildMode: null, capabilities: [], instances: [], routeCandidates: [] })
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Missing.jsx'] })
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Available.jsx'] })
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
    expect(rejectEarlier).toBeDefined()
    rejectEarlier?.()
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(3)
    expect(browser.openPreviewWebview).toHaveBeenLastCalledWith(expect.any(String), expect.any(Number),
      ['src/First.jsx', 'src/Available.jsx'])
    expect(browser.closePreviewWebview).not.toHaveBeenCalled()
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
  })

  it('keeps manual preview when a poll supersedes an unavailable manifest read', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'react',
      adapterVersion: '19.1.1', buildMode: 'developmentClient', capabilities: ['sourceMapping'],
      instances: [], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths: ['src/First.jsx'] } })
    await flushPromises()
    expect(browser.getPreviewAdapter).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterReady('react', '19.1.1'))
    const unavailable = { status: 'unavailable', adapterName: null, adapterVersion: null,
      buildMode: null, capabilities: [], instances: [], routeCandidates: [] }
    let finishManifestRead: ((value: unknown) => void) | undefined
    let finishPoll: ((value: unknown) => void) | undefined
    browser.getPreviewAdapter.mockImplementationOnce(() => new Promise(resolve => { finishManifestRead = resolve }))
    browser.getPreviewAdapter.mockImplementationOnce(() => new Promise(resolve => { finishPoll = resolve }))
    browser.openPreviewWebview.mockRejectedValueOnce(new Error('source unavailable'))
    await wrapper.setProps({ changedPaths: ['src/First.jsx', 'src/Missing.jsx'] })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledTimes(2)
    expect(browser.getPreviewAdapter).toHaveBeenCalledTimes(2)
    vi.advanceTimersByTime(PREVIEW_POLL_MS)
    expect(browser.getPreviewAdapter).toHaveBeenCalledTimes(3)
    expect(finishManifestRead).toBeDefined()
    finishManifestRead?.(unavailable)
    await flushPromises()
    expect(browser.closePreviewWebview).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain(PREVIEW_COPY.adapterUnavailable)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
    expect(finishPoll).toBeDefined()
    finishPoll?.(unavailable)
    await flushPromises()
    expect(browser.closePreviewWebview).not.toHaveBeenCalled()
  })

  it('shows only changed revision files and keeps manual navigation for an unmapped Vue file', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'vue',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [
        { instanceId: 'changed', source: { path: 'src/App.vue', line: 1, column: 1, evidence: 'runtimeComponent' }, rootId: 'vue-1' },
        { instanceId: 'other', source: { path: 'src/Other.vue', line: 1, column: 1, evidence: 'runtimeComponent' }, rootId: 'vue-1' },
      ], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props: { ...props,
      changedPaths: ['src/App.vue', 'src/Server.vue'], selectedPath: 'src/Server.vue' } })
    await flushPromises()
    expect(browser.getPreviewAdapter).toHaveBeenCalledWith(expect.any(String), ['src/App.vue', 'src/Server.vue'])
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    expect(adapter.attributes('data-mapping-status')).toBe('available')
    expect(adapter.findAll('li').length).toBeGreaterThan(0)
    expect(adapter.text()).toContain('src/App.vue')
    expect(adapter.text()).not.toContain('src/App.vue:1:1')
    expect(adapter.text()).not.toContain('src/Other.vue')
    expect(adapter.text()).toContain(PREVIEW_COPY.adapterUnmappedChanged(1))
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.back}"]`).trigger('click')
    expect(browser.navigatePreview).toHaveBeenCalled()
  })

  it('marks a changed server-only or unopened Vue file as unsupported without hiding manual preview', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'vue',
      adapterVersion: '1.0', buildMode: 'developmentSsrHydrated', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'other', source: { path: 'src/Other.vue', line: 1, column: 1,
        evidence: 'runtimeComponent' }, rootId: 'vue-1' }], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths: ['src/Server.vue'] } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    expect(adapter.attributes('data-mapping-status')).toBe('unsupported')
    expect(adapter.text()).toContain(PREVIEW_COPY.adapterNoChangedInstances)
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: other"]`).exists()).toBe(false)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).trigger('click')
    expect(browser.navigatePreview).toHaveBeenCalled()
  })

  it('maps loaded React files while review pagination is incomplete', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'react',
      adapterVersion: '19.1.1', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'react:1', source: { path: 'src/Card.jsx', line: 4, column: 2,
        evidence: 'runtimeComponent' }, rootId: 'root:1' }], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props: { ...props,
      changedPaths: ['src/Card.jsx'], changedPathsComplete: false, selectedPath: 'src/Card.jsx' } })
    await flushPromises()
    expect(browser.openPreviewWebview).toHaveBeenCalledWith(expect.any(String), expect.any(Number), ['src/Card.jsx'])
    expect(wrapper.get('[data-ui="preview.adapter"]').attributes('data-mapping-status')).toBe('available')
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain('src/Card.jsx:4:2')
  })

  it('keeps Vue source mapping unavailable until review pagination completes', async () => {
    runningSession()
    measuredSurface()
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'vue',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'vue-1:1', source: { path: 'src/Card.vue', line: 1, column: 1,
        evidence: 'runtimeComponent' }, rootId: 'vue-1' }], routeCandidates: [] })
    const wrapper = mount(GcPreviewPanel, { props: { ...props,
      changedPaths: ['src/Card.vue'], changedPathsComplete: false } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    expect(adapter.attributes('data-mapping-status')).toBe('unavailable')
    expect(adapter.text()).not.toContain(PREVIEW_COPY.adapterChangedFilesUnavailable)
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: vue-1:1"]`).exists()).toBe(false)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).trigger('click')
    expect(browser.navigatePreview).toHaveBeenCalled()
  })

  it('limits Svelte mappings to changed revision files and reports absent page instances', async () => {
    runningSession()
    measuredSurface()
    const record = preview.records.review as { settings: unknown }
    record.settings = { proposal: { ...proposalExecution, projectRoot: 'web' }, localAuthorization: null }
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [
        { instanceId: 'changed', source: { path: 'src/Item.svelte', line: 3, column: 2,
          evidence: 'compilerSourceMap' }, rootId: null },
        { instanceId: 'unchanged', source: { path: 'src/Other.svelte', line: 3, column: 2,
          evidence: 'compilerSourceMap' }, rootId: null },
      ], routeCandidates: [] })
    const changedPaths = ['web/src/Item.svelte', 'web/src/Server.svelte']
    expect(changedPaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths, changedPathsComplete: true } })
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
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPathsComplete: false } })
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain(PREVIEW_COPY.adapterChangedFilesUnavailable)
    expect(wrapper.find(`button[aria-label="${PREVIEW_COPY.adapterFocus}: unknown"]`).exists()).toBe(false)
    expect(wrapper.get(`button[aria-label="${PREVIEW_COPY.reload}"]`).attributes('disabled')).toBeUndefined()
  })

  it('reports rendered instances on another route without claiming the adapter is empty', async () => {
    runningSession()
    measuredSurface()
    const record = preview.records.review as { settings: unknown }
    record.settings = { proposal: { ...proposalExecution, projectRoot: 'web' }, localAuthorization: null }
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'other-route', source: { path: 'src/Other.svelte', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const changedPaths = ['web/src/Item.svelte']
    expect(changedPaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths, changedPathsComplete: true } })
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
    record.settings = { proposal: { ...proposalExecution, projectRoot: 'web' }, localAuthorization: null }
    browser.getPreviewAdapter.mockResolvedValueOnce({ status: 'available', adapterName: 'svelte',
      adapterVersion: '1.0', buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus'],
      instances: [{ instanceId: 'other-route', source: { path: 'src/Other.svelte', line: 3, column: 2,
        evidence: 'compilerSourceMap' }, rootId: null }], routeCandidates: [] })
    const changedPaths = ['web/src/Item.svelte', 'web/src/Server.svelte']
    expect(changedPaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths, changedPathsComplete: true } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    for (const path of changedPaths) {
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
    const changedPaths = [changedPath]
    expect(changedPaths.length).toBeGreaterThan(0)
    const wrapper = mount(GcPreviewPanel, { props: { ...props, changedPaths, changedPathsComplete: true } })
    await flushPromises()
    const adapter = wrapper.get('[data-ui="preview.adapter"]')
    expect(adapter.text()).not.toContain(PREVIEW_COPY.adapterUnavailable)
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
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).not.toContain(PREVIEW_COPY.adapterUnavailable)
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
    expect(wrapper.get('[data-ui="preview.adapter"]').attributes('data-mapping-status')).toBe('unsupported')
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterUnsupported)
    expect(wrapper.get('[data-ui="preview.adapter"]').text()).toContain(PREVIEW_COPY.adapterProduction)
    expect(wrapper.find(`button[aria-label^="${PREVIEW_COPY.adapterFocus}"]`).exists()).toBe(false)
  })
})
