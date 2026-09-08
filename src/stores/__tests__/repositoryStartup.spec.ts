import { createPinia, setActivePinia } from 'pinia'
import { expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'

import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import { childCommit, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { useRepositoryStore } from '@/stores/repository'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(), listDiffFiles: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

it('publishes usable history while status is pending and keeps status errors separate', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  let settle: (value: unknown) => void = () => { throw new Error('status not started') }
  commands.getRepositoryStatus.mockReturnValue(new Promise(resolve => { settle = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: [childCommit] })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  const store = useRepositoryStore()
  const wrapper = mount(GcCommitGraphView, { global: { plugins: [pinia] }, slots: { default: '<div data-history-ready>History visible</div>' } })
  const load = store.loadRepository('/repo')
  await flushPromises()
  expect(commands.getCommitIndexStatus).toHaveBeenCalledWith('/repo', null, false)
  expect(store.loadState).toBe('ready')
  expect(store.commitGraph).toHaveLength(1)
  expect(store.commitGraph[0]?.sha).toBe(childCommit.sha)
  expect(store.status).toBeNull()
  expect(wrapper.find('[data-history-ready]').exists()).toBe(true)
  settle({ status: 'error', error: { code: 'git', message: 'Status scan failed' } })
  await load
  expect(store.loadState).toBe('ready')
  expect(store.stagingError?.message).toBe('Status scan failed')
  expect(store.error).toBeNull()
  wrapper.unmount()
})


it('does not let delayed startup status overwrite a newer status refresh', async () => {
  setActivePinia(createPinia())
  let settle: (value: unknown) => void = () => { throw new Error('status not started') }
  commands.getRepositoryStatus.mockReturnValueOnce(new Promise(resolve => { settle = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: [childCommit] })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  const store = useRepositoryStore()
  const load = store.loadRepository('/repo')
  await flushPromises()
  const newer = { head: 'main', headSha: childCommit.sha, detached: false, entries: [] }
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: newer })
  await store.refreshStagingStatus()
  settle({ status: 'error', error: { code: 'git', message: 'Stale scan failed' } })
  await load
  expect(store.status).toEqual(newer)
  expect(store.stagingError).toBeNull()
})


it('keeps deep selections in a bounded separate cache without changing fallback graph order', async () => {
  setActivePinia(createPinia())
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
  const store = useRepositoryStore()
  store.$patch({ repoPath: '/repo', loadState: 'ready', commitGraph: [childCommit] })
  const deep = { ...childCommit, sha: 'd'.repeat(40), parents: [], summary: 'Deep indexed selection' }
  store.rememberIndexedCommit(deep)
  await store.selectCommit(deep.sha)
  expect(store.selectedCommit?.summary).toBe(deep.summary)
  for (let index = 0; index < 30; index += 1) store.rememberIndexedCommit({ ...deep, sha: index.toString(16).padStart(40, '0') })
  expect(store.indexedCommits).toHaveLength(16)
  expect(store.selectedCommit?.sha).toBe(deep.sha)
  expect(store.commitGraph).toEqual([childCommit])
})

it('starts indexing on open without waiting for the graph or mounting History', async () => {
  setActivePinia(createPinia())
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => undefined))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  let finishGraph: (value: unknown) => void = () => { throw new Error('graph not started') }
  commands.getCommitGraph.mockReturnValue(new Promise(resolve => { finishGraph = resolve }))
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Unavailable' } })
  const store = useRepositoryStore()
  const load = store.loadRepository('/automatic-index')
  await flushPromises()
  expect(store.loadState).toBe('loading')
  expect(commands.getCommitIndexStatus).toHaveBeenCalledWith('/automatic-index', null, false)
  finishGraph({ status: 'ok', data: [] })
  await load
  expect(store.loadState).toBe('ready')
})
