import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcHistoryCodeSearch from '@/components/molecules/GcHistoryCodeSearch.vue'
import { HISTORY_SEARCH_COPY } from '@/constants/historySearch'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({ issueJobSequence: vi.fn(), getJobProgress: vi.fn(), cancelJob: vi.fn() }))
const api = vi.hoisted(() => ({ searchHistory: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/api/historySearch', () => api)

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  commands.getJobProgress.mockResolvedValue({ status: 'ok', data: { completedUnits: 1, totalUnits: null } })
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
  expect(api.searchHistory).toHaveBeenCalledWith('/repo', { mode: 'occurrences', pattern: 'code', path: 'src/code.rs' }, { queryKey: 'history-search', sequence: 1 })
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
  expect(api.searchHistory).toHaveBeenCalledWith('/repo', { mode: 'occurrences', pattern: ' ', path: null }, { queryKey: 'history-search', sequence: 1 })
  expect(wrapper.get('[role="status"]').text()).toBe(HISTORY_SEARCH_COPY.empty)
})

it('preserves a trailing space in the repository path', async () => {
  api.searchHistory.mockResolvedValue({ status: 'ok', data: { hits: [], examined: 1, truncated: false } })
  const wrapper = mount(GcHistoryCodeSearch, { props: { repoPath: '/repo', available: true }, global: { plugins: [createPinia()] } })
  await wrapper.get('[data-ui="history-search.pattern"]').setValue('code')
  await wrapper.get('[data-ui="history-search.path"]').setValue('src/code.rs ')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(api.searchHistory).toHaveBeenCalledWith('/repo', { mode: 'occurrences', pattern: 'code', path: 'src/code.rs ' }, { queryKey: 'history-search', sequence: 1 })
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
  expect(commands.cancelJob).toHaveBeenCalledWith({ job: { queryKey: 'history-search', sequence: 1 }, reason: 'requestedByUser' })
  resolveResult({ status: 'ok', data: { hits: [{ sha, summary: 'Late' }], examined: 1, truncated: false } })
  await flushPromises()
  expect(wrapper.find('[data-history-hit]').exists()).toBe(false)
  expect(tasks.tasks.length).toBe(0)
})
