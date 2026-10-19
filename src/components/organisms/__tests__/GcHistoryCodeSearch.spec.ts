import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcHistoryCodeSearch from '@/components/organisms/GcHistoryCodeSearch.vue'
import { HISTORY_SEARCH_COPY, HISTORY_SEARCH_POLL_MS } from '@/constants/historySearch'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({ issueJobSequence: vi.fn(), getJobProgress: vi.fn(), cancelJob: vi.fn() }))
const api = vi.hoisted(() => ({ searchHistory: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/api/historySearch', () => api)

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  vi.spyOn(crypto, 'randomUUID').mockReturnValue('00000000-0000-4000-8000-000000000000')
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  commands.getJobProgress.mockResolvedValue({ status: 'ok', data: { job: { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, phase: { kind: 'running' }, completedUnits: 1, totalUnits: null } })
})

it('shows a compact accessible search row with short placeholders and closes on Escape', async () => {
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [createPinia()] } })
  const toolbar = wrapper.get('[role="toolbar"]')
  expect(toolbar.attributes('aria-label')).toBe(HISTORY_SEARCH_COPY.heading)
  expect(toolbar.findAll('select, input, button')).toHaveLength(5)
  expect(wrapper.get('[data-ui="history-search.pattern"]').attributes('placeholder')).toBe(HISTORY_SEARCH_COPY.patternPlaceholder)
  expect(wrapper.get('[data-ui="history-search.path"]').attributes('placeholder')).toBe(HISTORY_SEARCH_COPY.pathPlaceholder)
  expect(wrapper.get('[data-ui="history-search.path"]').attributes('aria-label')).toBe(HISTORY_SEARCH_COPY.path)
  await wrapper.get('[data-ui="history-search.pattern"]').trigger('keydown', { key: 'Escape' })
  expect(wrapper.emitted('close')).toHaveLength(1)
})

it('searches code history and opens a hit in the graph', async () => {
  const sha = 'a'.repeat(40)
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [{ sha, summary: 'Add code' }], examined: 2, truncated: false } })
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('[data-ui="history-search.path"]').setValue('src/code.rs')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(api.searchHistory).toHaveBeenCalledWith('/repo', { mode: 'occurrences', pattern: 'code', path: 'src/code.rs' }, { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, expect.any(Object))
  expect(wrapper.find(`[data-history-hit="${sha}"]`).exists()).toBe(true)
  await wrapper.get(`[data-history-hit="${sha}"]`).trigger('click')
  expect(wrapper.emitted('reveal')).toEqual([[sha]])
  expect(useBackgroundTasksStore(pinia).tasks.length).toBe(0)
})

it('searches for a whitespace-only literal pattern', async () => {
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [], examined: 1, truncated: false } })
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [createPinia()] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue(' ')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(api.searchHistory).toHaveBeenCalledWith('/repo', { mode: 'occurrences', pattern: ' ', path: null }, { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, expect.any(Object))
  expect(wrapper.get('[role="status"]').text()).toBe(HISTORY_SEARCH_COPY.empty)
})

it('preserves a trailing space in the repository path', async () => {
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [], examined: 1, truncated: false } })
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [createPinia()] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('[data-ui="history-search.path"]').setValue('src/code.rs ')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(api.searchHistory).toHaveBeenCalledWith('/repo', { mode: 'occurrences', pattern: 'code', path: 'src/code.rs ' }, { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, expect.any(Object))
  expect(wrapper.get('[role="status"]').text()).toBe(HISTORY_SEARCH_COPY.empty)
})

it('clears stale hits and renders unavailable when the repository disappears', async () => {
  const sha = 'b'.repeat(40)
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [{ sha, summary: 'Remove code' }], examined: 1, truncated: false } })
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [createPinia()] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(wrapper.find(`[data-history-hit="${sha}"]`).exists()).toBe(true)
  await wrapper.setProps({ repoPath: null, available: false })
  expect(wrapper.find(`[data-history-hit="${sha}"]`).exists()).toBe(false)
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
})

it('rejects malformed search results without showing misleading hits', async () => {
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [{ sha: '../wrong', summary: 'Wrong' }], examined: 1, truncated: false } })
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(wrapper.find('[data-history-hit]').exists()).toBe(false)
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  expect(useMessagesStore(pinia).items.some(item => item.text === HISTORY_SEARCH_COPY.invalidResult)).toBe(true)
})

it.each(['returned', 'rejected'] as const)('retries a %s search failure from Messages with the original request', async outcome => {
  const failure = { code: 'transport', message: 'Search temporarily unavailable' }
  const sha = 'd'.repeat(40)
  if (outcome === 'returned') api.searchHistory.mockResolvedValueOnce({ status: 'error', error: failure })
  else api.searchHistory.mockRejectedValueOnce(failure)
  api.searchHistory.mockResolvedValueOnce({ status: 'ok', data: {
    hits: [{ sha, summary: 'Recovered' }], examined: 1, truncated: false,
  } })
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('original')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  const messages = useMessagesStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  expect(api.searchHistory).toHaveBeenCalledTimes(1)
  expect(tasks.failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  const message = messages.items[0]
  expect(message?.action?.disabled?.()).toBe(false)
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('changed')
  await messages.act(message!.id)
  await flushPromises()
  expect(api.searchHistory).toHaveBeenCalledTimes(2)
  expect(api.searchHistory.mock.calls[1]?.[1]).toEqual({ mode: 'occurrences', pattern: 'original', path: null })
  expect(wrapper.find(`[data-history-hit="${sha}"]`).exists()).toBe(true)
  expect(tasks.failures).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
})

it('publishes invalid input and truncation without inline notices', async () => {
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [], examined: 1, truncated: true } })
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('form').trigger('submit')
  expect(wrapper.text()).not.toContain(HISTORY_SEARCH_COPY.invalid)
  expect(useMessagesStore(pinia).items).toEqual([expect.objectContaining({ text: HISTORY_SEARCH_COPY.invalid })])
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(wrapper.text()).not.toContain(HISTORY_SEARCH_COPY.truncated)
  expect(useMessagesStore(pinia).items).toEqual(expect.arrayContaining([
    expect.objectContaining({ text: HISTORY_SEARCH_COPY.truncated, severity: 'warning' }),
  ]))
})

it('cancels a running job and ignores its late result', async () => {
  const sha = 'c'.repeat(40)
  let resolveResult: (value: unknown) => void = () => undefined
  api.searchHistory.mockReturnValue(new Promise(resolve => { resolveResult = resolve }))
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  const tasks = useBackgroundTasksStore(pinia)
  expect(tasks.tasks.length).toBe(1)
  tasks.tasks[0]?.cancel?.()
  await flushPromises()
  expect(commands.cancelJob).toHaveBeenCalledWith({ job: { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, reason: 'requestedByUser' })
  resolveResult({ status: 'ok', data: { hits: [{ sha, summary: 'Late' }], examined: 1, truncated: false } })
  await flushPromises()
  expect(wrapper.find('[data-history-hit]').exists()).toBe(false)
  expect(tasks.tasks.length).toBe(0)
})

it('clears running state and task when a search is superseded', async () => {
  api.searchHistory.mockResolvedValue({ status: 'superseded' })
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(wrapper.get('[data-ui="history-search.submit"]').attributes('disabled')).toBeUndefined()
  expect(useBackgroundTasksStore(pinia).tasks).toHaveLength(0)
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
})

it.each(['returned', 'rejected'] as const)('keeps a %s superseded search silent', async outcome => {
  const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older search was superseded' }
  if (outcome === 'returned') api.searchHistory.mockResolvedValueOnce({ status: 'error', error: failure })
  else api.searchHistory.mockRejectedValueOnce(failure)
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('form').trigger('submit')
  await flushPromises()

  expect(api.searchHistory).toHaveBeenCalledOnce()
  expect(wrapper.get('[data-ui="history-search.submit"]').attributes('disabled')).toBeUndefined()
  expect(useBackgroundTasksStore(pinia).tasks).toHaveLength(0)
  expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  expect(useMessagesStore(pinia).items).toHaveLength(0)
})

it('lets a newer search retain its running state after the old result is superseded', async () => {
  let finishFirst: (value: unknown) => void = () => undefined
  let finishSecond: (value: unknown) => void = () => undefined
  api.searchHistory
    .mockImplementationOnce(() => new Promise(resolve => { finishFirst = resolve }))
    .mockImplementationOnce(() => new Promise(resolve => { finishSecond = resolve }))
  commands.issueJobSequence.mockResolvedValueOnce({ status: 'ok', data: 1 })
    .mockResolvedValueOnce({ status: 'ok', data: 2 })
  const pinia = createPinia()
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('first')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('second')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  finishFirst({ status: 'superseded' })
  await flushPromises()
  expect(wrapper.get('[data-ui="history-search.submit"]').attributes('disabled')).toBeDefined()
  expect(useBackgroundTasksStore(pinia).tasks).toHaveLength(1)
  finishSecond({ status: 'ok', data: { hits: [], examined: 1, truncated: false } })
  await flushPromises()
  expect(wrapper.get('[data-ui="history-search.submit"]').attributes('disabled')).toBeUndefined()
  expect(useBackgroundTasksStore(pinia).tasks).toHaveLength(0)
})

it('moves a production history search from queued to running from its job snapshot', async () => {
  vi.useFakeTimers()
  try {
    let resolveResult: (value: unknown) => void = () => undefined
    api.searchHistory.mockReturnValue(new Promise(resolve => { resolveResult = resolve }))
    commands.getJobProgress
      .mockResolvedValueOnce({ status: 'ok', data: { job: { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, phase: { kind: 'queued' }, completedUnits: 0, totalUnits: null } })
      .mockResolvedValueOnce({ status: 'ok', data: { job: { queryKey: 'history-search:00000000-0000-4000-8000-000000000000', sequence: 1 }, phase: { kind: 'running' }, completedUnits: 1, totalUnits: null } })
    const pinia = createPinia()
    const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    await vi.advanceTimersByTimeAsync(HISTORY_SEARCH_POLL_MS)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    await vi.advanceTimersByTimeAsync(HISTORY_SEARCH_POLL_MS)
    expect(tasks.tasks[0]?.phase).toBe('running')
    expect(tasks.tasks[0]?.queuedWaitMs).toBe(2 * HISTORY_SEARCH_POLL_MS)
    resolveResult({ status: 'ok', data: { hits: [], examined: 1, truncated: false } })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    wrapper.unmount()
  } finally {
    vi.useRealTimers()
  }
})
