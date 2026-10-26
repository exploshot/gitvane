import { graphData } from '@/tests/support/graphData'
import { enableAutoUnmount, flushPromises, mount, shallowMount, type VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import { useMessagesStore } from '@/stores/messages'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import { workingTreeRowKey } from '@/composables/useWorkingTreeRows'
import { STAGING_COPY } from '@/constants/staging'
import { REVIEW_HOTSPOT_INDEX_POLL_MS } from '@/constants/reviewAnalysis'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS, STATUS_CODE_LETTERS } from '@/constants/repositoryStatus'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/repositoryUnavailable'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { commands } from '@/types/generated/bindings'
import type { RepositoryStatus } from '@/types/generated/bindings'

const { fetchCommitGraph, fetchBranches, fetchRepositoryStatus, fetchRepositoryChangeTokenSeed,
  fetchSubmodules, fetchSubmoduleInspection, cancelSubmoduleJob } = vi.hoisted(() => ({
  fetchCommitGraph: vi.fn(),
  fetchBranches: vi.fn(),
  fetchRepositoryStatus: vi.fn(),
  fetchRepositoryChangeTokenSeed: vi.fn(),
  fetchSubmodules: vi.fn(),
  fetchSubmoduleInspection: vi.fn(),
  cancelSubmoduleJob: vi.fn(),
}))

vi.mock('@/composables/useRepository', () => ({
  fetchCommitGraph,
  fetchBranches,
  fetchRepositoryStatus,
  fetchRepositoryChangeTokenSeed,
  fetchSubmodules,
  fetchSubmoduleInspection,
  cancelSubmoduleJob,
}))
vi.mock('@/api/ownershipGaps', () => ({ getOwnershipGaps: vi.fn() }))

const { useRepositoryStore } = await import('@/stores/repository')

enableAutoUnmount(afterEach)

const REPO_PATH = '/status-panel-test'
const emptyStatus: RepositoryStatus = { head: null, headSha: null, detached: false, entries: [] }
const changedStatus: RepositoryStatus = {
  ...emptyStatus,
  entries: [
    { path: 'both.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'modified' },
    { path: 'new.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
    { path: 'renamed.ts', origPath: 'old.ts', indexStatus: 'renamed', worktreeStatus: 'unmodified' },
    { path: 'conflict.ts', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' },
    { path: 'ignored.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'ignored' },
  ],
}
const EXPECTED_ROWS_PER_GROUP = { staged: 2, unstaged: 2, untracked: 1 } as const
const EXPECTED_ROW_COUNT = 5
const EXPECTED_LIST_ITEM_COUNT = EXPECTED_ROW_COUNT + REPOSITORY_STATUS_GROUPS.length
const SHARED_PATH = 'both.ts'
const EXPECTED_SHARED_ROW_GROUPS = ['staged', 'unstaged'] as const
const SCROLL_HOST_WIDTH_PX = 400
const SCROLLBAR_WIDTH_PX = 15

beforeEach(() => {
  vi.spyOn(commands, 'listRemotes').mockResolvedValue({ status: 'ok', data: [] })
  vi.mocked(getOwnershipGaps).mockReset().mockResolvedValue({ state: 'available', since: 0,
    codeownersPath: 'CODEOWNERS', files: [], directories: [] })
  fetchCommitGraph.mockReset().mockResolvedValue({ status: 'ok', data: graphData([]) })
  fetchBranches.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  fetchRepositoryStatus.mockReset().mockResolvedValue({ status: 'ok', data: emptyStatus })
  fetchRepositoryChangeTokenSeed.mockReset().mockResolvedValue(null)
  fetchSubmodules.mockReset().mockResolvedValue({ status: 'ok', data: { entries: [], truncation: null, issues: [] } })
  fetchSubmoduleInspection.mockReset()
  cancelSubmoduleJob.mockReset().mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
  localStorage.clear()
})

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
})

function mountPanel() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const recents = useRecentRepositories(pinia)
  vi.spyOn(recents, 'load').mockResolvedValue()
  vi.spyOn(recents, 'recordRepository').mockImplementation(() => {})
  const store = useRepositoryStore(pinia)
  const messages = useMessagesStore(pinia)
  store.registerTab('status-panel-test-tab')
  const wrapper = mount(GcRepositoryStatusPanel, { global: { plugins: [pinia] } })
  return { pinia, store, messages, wrapper }
}

function expectStatusRead() {
  expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
  expect(fetchRepositoryStatus.mock.calls[0]?.[0]).toBe(REPO_PATH)
}

describe('GcRepositoryStatusPanel', () => {
  it('shows owner coverage gaps for the active repository and clears them when it disappears', async () => {
    vi.mocked(getOwnershipGaps).mockResolvedValueOnce({
      state: 'available', since: 0, codeownersPath: 'CODEOWNERS',
      files: [{ path: 'src/hotspot.rs', commitCount: 2, insertions: 12, deletions: 0 }],
      directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
    })
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, status: emptyStatus, loadState: 'ready' })
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledWith(REPO_PATH, expect.any(Number))
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-owners').text()).toContain('src/hotspot.rs')
    store.$patch({ repoPath: null, status: null, loadState: 'error' })
    await nextTick()
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(false)
  })

  it('keeps transient ownership indexing out of inline repository notes', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps).mockResolvedValueOnce({ state: 'indexBuilding' })
      .mockResolvedValueOnce({ state: 'indexBuilding' })
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, status: emptyStatus, loadState: 'ready' })
    await nextTick()
    await nextTick()
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-owners-unavailable').exists()).toBe(false)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(REVIEW_HOTSPOT_INDEX_POLL_MS)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-owners-unavailable').exists()).toBe(false)
  })

  it.each([
    { query: 'new.ts', selector: '[data-stage-all]', verb: 'stage', path: 'new.ts', label: STAGING_COPY.stageFiltered },
    { query: 'renamed.ts', selector: '[data-unstage-all]', verb: 'unstage', path: 'renamed.ts', label: STAGING_COPY.unstageFiltered },
  ] as const)('limits $verb all to files matching the visible search', async ({ query, selector, verb, path, label }) => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, status: changedStatus, loadState: 'ready' })
    const mutate = vi.spyOn(store, 'mutateFiles').mockResolvedValue()
    await nextTick()
    expect(wrapper.findAll('[data-working-tree-row]')).toHaveLength(EXPECTED_ROW_COUNT)
    await wrapper.get('[data-file-search]').setValue(query)
    expect(wrapper.findAll('[data-working-tree-row]')).toHaveLength(1)
    expect(wrapper.get(selector).text()).toBe(label)
    await wrapper.get(selector).trigger('click')
    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith([path], verb)
  })

  it('shows idle state before opening a repository', () => {
    const { wrapper } = mountPanel()
    expect(wrapper.get('section').attributes('aria-label')).toBe(REPOSITORY_STATUS_COPY.heading)
    expect(wrapper.text()).toContain(REPOSITORY_STATUS_COPY.idle)
  })

  it('hides stale changes without rendering an inline loading note', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ status: changedStatus, loadState: 'ready' })
    await nextTick()
    expect(wrapper.findAll('li')).toHaveLength(EXPECTED_LIST_ITEM_COUNT)
    store.loadState = 'loading'
    await nextTick()
    expect(wrapper.get('section').attributes('aria-busy')).toBe('true')
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.loading)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('keeps every working-tree row a direct list item of the scroll list', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ status: changedStatus, loadState: 'ready' })
    await nextTick()
    const list = wrapper.get('[data-ui="working-tree-scroll"]')
    expect(list.element.tagName).toBe('UL')
    const children = [...list.element.children]
    expect(children.length).toBeGreaterThan(REPOSITORY_STATUS_GROUPS.length)
    expect(children).toHaveLength(EXPECTED_LIST_ITEM_COUNT)
    expect(children.filter(child => child.tagName === 'LI')).toHaveLength(children.length)
    const rowHosts = children.filter(child => child.querySelector('[data-working-tree-row]') !== null)
    expect(rowHosts).toHaveLength(EXPECTED_ROW_COUNT)
  })

  it('shows a compact known-clean state without empty search and table controls', async () => {
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expectStatusRead()
    expect(wrapper.text()).toContain(REPOSITORY_STATUS_COPY.clean)
    expect(wrapper.get('[data-ui="working-tree-notice"]').attributes('role')).toBe('status')
    expect(wrapper.get('[data-ui="working-tree-notice"]').classes()).toContain('gc-empty-state--inline')
    expect(wrapper.find('[data-working-tree-header]').exists()).toBe(false)
    expect(wrapper.find('[data-file-search]').exists()).toBe(false)
    expect(REPOSITORY_STATUS_GROUPS.length).toBeGreaterThan(0)
    for (const group of REPOSITORY_STATUS_GROUPS) {
      expect(wrapper.findAll(`[data-status-group="${group}"]`)).toHaveLength(0)
      expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.groups[group])
    }
    expect(wrapper.findAllComponents(GcWorkingTreeRow)).toHaveLength(0)
  })

  it('never announces clean while status is loading, unknown or failed', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, loadState: 'loading', status: emptyStatus })
    await nextTick()
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
    store.$patch({ loadState: 'ready', status: null })
    await nextTick()
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
    store.$patch({ status: emptyStatus, stagingError: { code: 'git', message: 'Status read failed' } })
    await nextTick()
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
  })

  it('renders repository loss with its typed recovery state', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, loadState: 'error', status: null,
      error: { code: 'repository_path_unavailable', message: 'repository folder disappeared' } })
    await nextTick()

    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
  })

  it('renders the shared repository unavailable state when the repository leaves the session', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, loadState: 'error', status: null, unavailableScope: 'repository',
      error: { code: 'repository_not_in_session', message: 'Repository session ended' } })
    await nextTick()

    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.repository.title)
    expect(wrapper.find('[data-status-retry]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.idle)
  })

  it('keeps generic repository load failures neutral and retryable', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, loadState: 'error', status: null,
      error: { code: 'scheduler_saturated', message: 'scheduler saturated' } })
    await nextTick()

    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.loadFailure.title)
    expect(wrapper.find('[data-status-retry]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('scheduler saturated')
  })

  it('expresses group membership per row at the History row height', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expectStatusRead()
    const rows = wrapper.findAllComponents(GcWorkingTreeRow)
    expect(rows).toHaveLength(EXPECTED_ROW_COUNT)
    expect(rows.map((row: VueWrapper<InstanceType<typeof GcWorkingTreeRow>>) => row.props('group')))
      .toEqual(['staged', 'staged', 'unstaged', 'unstaged', 'untracked'])
    for (const row of rows) {
      expect(row.attributes('style')).toContain(`height: ${COMMIT_ROW_HEIGHT_PX}px`)
    }
    expect(REPOSITORY_STATUS_GROUPS.length).toBeGreaterThan(0)
    for (const group of REPOSITORY_STATUS_GROUPS) {
      expect(wrapper.findAll(`[data-status-group="${group}"]`)).toHaveLength(EXPECTED_ROWS_PER_GROUP[group])
    }
    const staged = wrapper.findAll('[data-status-group="staged"]')
    expect(staged.map((row) => row.attributes('data-working-tree-row'))).toEqual(['both.ts', 'renamed.ts'])
    expect(staged[1].text()).toContain(REPOSITORY_STATUS_COPY.renamedPath('old.ts', 'renamed.ts'))
    expect(staged[0].get('[data-status-code]').text()).toBe(STATUS_CODE_LETTERS.added)
    const unstaged = wrapper.findAll('[data-status-group="unstaged"]')
    expect(unstaged.map((row) => row.attributes('data-working-tree-row'))).toEqual(['both.ts', 'conflict.ts'])
    expect(unstaged[0].get('[data-status-code]').text()).toBe(STATUS_CODE_LETTERS.modified)
    expect(unstaged[1].get('[data-status-code]').attributes('aria-label')).toBe(REPOSITORY_STATUS_COPY.statuses.conflicted)
    const untracked = wrapper.findAll('[data-status-group="untracked"]')
    expect(untracked.map((row) => row.attributes('data-working-tree-row'))).toEqual(['new.ts'])
    expect(untracked[0].get('[data-status-code]').text()).toBe(STATUS_CODE_LETTERS.untracked)
    expect(wrapper.text()).not.toContain('ignored.ts')
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
  })

  it('emits the selected path with its group and marks only that row', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    const rows = wrapper.findAll('[data-working-tree-row]')
    expect(rows).toHaveLength(EXPECTED_ROW_COUNT)
    await rows[4].get('button').trigger('click')
    expect(wrapper.emitted('select')).toEqual([['new.ts', 'untracked']])
    await wrapper.setProps({ selectedKey: workingTreeRowKey('untracked', 'new.ts') })
    const selected = wrapper.findAll('[data-selected="true"]')
    expect(selected).toHaveLength(1)
    expect(selected[0].attributes('data-working-tree-row')).toBe('new.ts')
  })

  it('marks only the clicked group when one path is both staged and unstaged', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    const shared = wrapper.findAll(`[data-working-tree-row="${SHARED_PATH}"]`)
    expect(shared).toHaveLength(EXPECTED_SHARED_ROW_GROUPS.length)
    expect(shared.map((row) => row.attributes('data-status-group'))).toEqual([...EXPECTED_SHARED_ROW_GROUPS])
    await shared[1].get('button').trigger('click')
    expect(wrapper.emitted('select')).toEqual([[SHARED_PATH, 'unstaged']])
    await wrapper.setProps({ selectedKey: workingTreeRowKey('unstaged', SHARED_PATH) })
    const selected = wrapper.findAll('[data-selected="true"]')
    expect(selected).toHaveLength(1)
    expect(selected[0].attributes('data-working-tree-row')).toBe(SHARED_PATH)
    expect(selected[0].attributes('data-status-group')).toBe('unstaged')
    await wrapper.setProps({ selectedKey: workingTreeRowKey('staged', SHARED_PATH) })
    const restaged = wrapper.findAll('[data-selected="true"]')
    expect(restaged).toHaveLength(1)
    expect(restaged[0].attributes('data-status-group')).toBe('staged')
  })

  it('offsets the column header by the row list scrollbar width', async () => {
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(SCROLL_HOST_WIDTH_PX)
    vi.spyOn(Element.prototype, 'clientWidth', 'get').mockReturnValue(SCROLL_HOST_WIDTH_PX - SCROLLBAR_WIDTH_PX)
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    await nextTick()
    await nextTick()
    await nextTick()
    expect(wrapper.findAll('[data-working-tree-row]')).toHaveLength(EXPECTED_ROW_COUNT)
    expect(wrapper.findAll('[data-ui="working-tree-scroll"]')).toHaveLength(1)
    expect(wrapper.get('[data-working-tree-header]').attributes('style')).toContain(`margin-right: ${SCROLLBAR_WIDTH_PX}px`)
  })

  it('keeps a long error message reachable outside the row list', async () => {
    const error = { code: 'status', message: 'Status unavailable' }
    fetchRepositoryStatus.mockResolvedValue({ status: 'error', error })
    const { store, messages, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    await flushPromises()
    expect(store.loadState).toBe('error')
    expect(store.status).toBeNull()
    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.loadFailure.title)
    expect(wrapper.findAll('[data-ui="working-tree-scroll"]')).toHaveLength(0)
    const notices = wrapper.findAll('[data-ui="working-tree-notice"]')
    expect(notices).toHaveLength(1)
    expect(notices[0].classes()).toContain('overflow-y-auto')
    expect(notices[0].text()).not.toContain(error.message)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    expect(messages.items.filter(item => item.text.includes(error.message))).toHaveLength(1)
  })

  it('publishes one failed status load with the sidebar and panel mounted', async () => {
    const error = { code: 'status', message: 'Status read refused' }
    fetchRepositoryStatus.mockResolvedValue({ status: 'error', error })
    const { pinia, store, messages, wrapper } = mountPanel()
    const sidebar = mount(GcWorkspaceSidebar, { props: { now: Date.now() }, global: { plugins: [pinia] } })

    await store.loadRepository(REPO_PATH)
    await flushPromises()

    const published = messages.items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(sidebar.exists()).toBe(true)
  })

  it('keeps scheduler-saturated status queued with the sidebar and panel mounted', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const error = { code: 'scheduler_saturated', message: 'Status scheduler is full' }
    fetchRepositoryStatus.mockResolvedValueOnce({ status: 'error', error })
      .mockResolvedValueOnce({ status: 'error', error })
      .mockResolvedValueOnce({ status: 'error', error })
      .mockResolvedValue({ status: 'ok', data: emptyStatus })
    const { pinia, store, messages, wrapper } = mountPanel()
    const sidebar = mount(GcWorkspaceSidebar, { props: { now: Date.now() }, global: { plugins: [pinia] } })

    const loading = store.loadRepository(REPO_PATH)
    await flushPromises()

    expect(fetchRepositoryStatus).toHaveBeenCalledOnce()
    expect(store.status).toBeNull()
    expect(wrapper.attributes('aria-busy')).toBe('true')
    expect(messages.items.filter(item => item.text === error.message)).toHaveLength(0)
    for (let attempt = 1; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(attempt >= TRANSIENT_READ_RETRY.attempts
        ? TRANSIENT_READ_RETRY.waitDelayMs
        : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
    }
    await loading
    await flushPromises()

    const published = messages.items.filter(item => item.text === error.message)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(store.status).toEqual(emptyStatus)
    expect(store.loadState).toBe('ready')
    expect(published).toHaveLength(0)
    expect(wrapper.attributes('aria-busy')).toBe('false')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(sidebar.exists()).toBe(true)
  })

  it('publishes one message for a failed repository graph load', async () => {
    const error = { code: 'git', message: 'Graph load failed' }
    fetchCommitGraph.mockResolvedValue({ status: 'error', error })
    const { pinia, store, messages, wrapper } = mountPanel()
    const sidebar = mount(GcWorkspaceSidebar, { props: { now: Date.now() }, global: { plugins: [pinia] } })

    await store.loadRepository(REPO_PATH)
    await flushPromises()

    expect(fetchCommitGraph).toHaveBeenCalledTimes(1)
    expect(store.graphLoadError).toEqual(error)
    const graphMessages = messages.items.filter(item => item.text === error.message)
    expect(graphMessages).toHaveLength(1)
    expect(graphMessages[0]?.count).toBe(1)
    expect(graphMessages[0]?.failure?.code).toBe(error.code)
    expect(wrapper.exists()).toBe(true)
    expect(sidebar.exists()).toBe(true)
  })

  it('keeps a status failure after a delayed graph load and publishes one message', async () => {
    let finishGraph: ((result: { status: 'ok'; data: ReturnType<typeof graphData> }) => void) | undefined
    fetchCommitGraph.mockReturnValue(new Promise(resolve => { finishGraph = resolve }))
    const error = { code: 'status', message: 'Status scan failed' }
    fetchRepositoryStatus.mockResolvedValue({ status: 'error', error })
    const { store, messages, wrapper } = mountPanel()

    const load = store.loadRepository(REPO_PATH)
    await flushPromises()
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(fetchCommitGraph).toHaveBeenCalledTimes(1)
    expect(store.loadState).toBe('error')
    expect(finishGraph).toBeTypeOf('function')
    finishGraph?.({ status: 'ok', data: graphData([]) })
    await load
    await flushPromises()

    expect(store.loadState).toBe('error')
    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.loadFailure.title)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    expect(messages.items.filter(item => item.text === error.message)).toHaveLength(1)
  })

  it('surfaces a typed status IPC error after clearing previously rendered changes', async () => {
    const { store, messages, wrapper } = mountPanel()
    store.$patch({ loadState: 'ready', status: changedStatus })
    await nextTick()
    expect(wrapper.findAll('li')).toHaveLength(EXPECTED_LIST_ITEM_COUNT)
    const error = { code: 'status', message: 'Status unavailable' }
    fetchRepositoryStatus.mockResolvedValue({ status: 'error', error })
    await store.loadRepository(REPO_PATH)
    expectStatusRead()
    expect(messages.items.at(-1)?.text).toContain(error.message)
    expect(wrapper.text()).not.toContain(error.message)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('surfaces a rejected IPC invocation', async () => {
    fetchRepositoryStatus.mockRejectedValue(new Error('Connection lost'))
    const { store, messages, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expectStatusRead()
    expect(messages.items.at(-1)?.text).toContain('Connection lost')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Connection lost')
  })

  it('does not publish manually patched staging failures', async () => {
    const { store, messages, wrapper } = mountPanel()
    store.$patch({
      loadState: 'ready',
      status: changedStatus,
      stagingError: { code: 'staging', message: 'Locked' },
    })
    await nextTick()
    expect(messages.items).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.unavailable)

    store.$patch(state => {
      state.status = null
      state.stagingError = { code: 'git', message: 'Status scan failed' }
    })
    await nextTick()
    expect(wrapper.findAll('[role="alert"]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain('Status scan failed')
    expect(messages.items).toHaveLength(0)
  })

  it('does not publish malformed entries patched into the panel', () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('status-panel-test-tab')
    store.$patch({
      loadState: 'ready',
      status: { ...emptyStatus, entries: [{ path: '<script>bad</script>', indexStatus: 'unknown' }] } as never,
    })
    const wrapper = mount(GcRepositoryStatusPanel, { global: { plugins: [pinia] } })
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('rejects malformed entries without silently displaying a clean repository', async () => {
    const { store, messages, wrapper } = mountPanel()
    store.$patch({ loadState: 'ready', status: changedStatus })
    await nextTick()
    expect(wrapper.findAll('li')).toHaveLength(EXPECTED_LIST_ITEM_COUNT)
    fetchRepositoryStatus.mockResolvedValue({
      status: 'ok',
      data: { ...emptyStatus, entries: [{ path: '<script>bad</script>', indexStatus: 'unknown' }] },
    })
    await store.loadRepository(REPO_PATH)
    await flushPromises()
    expectStatusRead()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    expect(messages.items.at(-1)?.text).toContain(SHELL_COPY.invalidDto)
    expect(wrapper.findAll('li')).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
  })

  it('mounts the ready graph and working tree together through the view slot', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('status-panel-test-tab')
    const wrapper = shallowMount(GcRepositoryView, {
      global: { plugins: [pinia], stubs: {
        GcSurface: false,
        GcCommitGraphPanel: false,
        GcCommitGraphView: false,
        GcCommitGraphList: true,
        GcRepositoryStatusPanel: false,
        GcContextMenu: false,
      } },
    })
    store.$patch({
      loadState: 'ready',
      status: changedStatus,
      commitGraph: [{
        sha: 'commit', parents: [], summary: 'Commit', body: null,
        author: { name: 'Author', email: 'test@example.com', timestamp: 0, offsetMinutes: 0 },
        committer: { name: 'Author', email: 'test@example.com', timestamp: 0, offsetMinutes: 0 },
      }],
      commitGraphLayout: [{ sha: 'commit', row: 0, lane: 0, edges: [] }],
    })
    await nextTick()
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
    expect(wrapper.getComponent({ name: 'GcCommitGraphList' }).props('commits')).toEqual(store.commitGraph)
    expect(wrapper.getComponent(GcRepositoryStatusPanel).findAll('li')).toHaveLength(EXPECTED_LIST_ITEM_COUNT)
  })

  it('stages and unstages the selected row from the plus and minus keys', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expect(wrapper.findAll('[data-working-tree-row]')).toHaveLength(EXPECTED_ROW_COUNT)
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    await wrapper.setProps({ selectedKey: workingTreeRowKey('untracked', 'new.ts') })
    await wrapper.get('section').trigger('keydown', { key: '+' })
    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith('new.ts', 'stage')
    await wrapper.setProps({ selectedKey: workingTreeRowKey('staged', SHARED_PATH) })
    await wrapper.get('section').trigger('keydown', { key: '-' })
    expect(mutate).toHaveBeenCalledTimes(2)
    expect(mutate).toHaveBeenLastCalledWith(SHARED_PATH, 'unstage')
    await wrapper.setProps({ selectedKey: null })
    await wrapper.get('section').trigger('keydown', { key: '+' })
    expect(mutate).toHaveBeenCalledTimes(2)
  })

  it('mutates once when the row shortcut and the panel selection cover the same row', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    const rows = wrapper.findAll('[data-working-tree-row]')
    expect(rows).toHaveLength(EXPECTED_ROW_COUNT)
    await wrapper.setProps({ selectedKey: workingTreeRowKey('untracked', 'new.ts') })
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    await rows[4].trigger('keydown', { key: '+' })
    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith('new.ts', 'stage')
  })

  it('ignores the stage shortcut on an already staged row', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    const rows = wrapper.findAll('[data-working-tree-row]')
    expect(rows).toHaveLength(EXPECTED_ROW_COUNT)
    await wrapper.setProps({ selectedKey: workingTreeRowKey('staged', SHARED_PATH) })
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)

    await rows[0].trigger('keydown', { key: '+' })
    await wrapper.get('section').trigger('keydown', { key: '+' })
    await wrapper.setProps({ selectedKey: workingTreeRowKey('untracked', 'new.ts') })
    await rows[0].trigger('keydown', { key: '+' })

    expect(mutate).not.toHaveBeenCalled()
  })
})
