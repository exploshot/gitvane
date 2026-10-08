import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_DEFAULT_WIDTH_PX, PREVIEW_RESIZE_STEP_PX } from '@/constants/preview'

const preview = vi.hoisted(() => ({ records: {} as Record<string, unknown>, open: vi.fn(), refresh: vi.fn(), start: vi.fn(), stop: vi.fn() }))
vi.mock('@/stores/preview', () => ({ usePreviewStore: () => preview }))

const OID_LENGTH = 40
const REVISION = 'a'.repeat(OID_LENGTH)
const props = { tabId: 'review', repositoryPath: '/repo', pullRequestId: 'pull:1', revision: REVISION, width: PREVIEW_PANEL_DEFAULT_WIDTH_PX }
enableAutoUnmount(afterEach)

beforeEach(() => {
  vi.clearAllMocks()
  preview.records = {}
})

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

  it('shows the forwarded endpoint while the embedded browser is unavailable', () => {
    preview.records.review = { key: 'review', revision: REVISION, identity: null, settings: null,
      staleRevision: null, unavailable: null, error: null, loading: false, starting: false, stopping: false,
      session: { identity: { revision: REVISION }, generation: 2, phase: 'running', connection: 'connected',
        endpoint: 'http://127.0.0.1:45678', logs: [], droppedLogBytes: 0 } }
    const wrapper = mount(GcPreviewPanel, { props })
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
})
