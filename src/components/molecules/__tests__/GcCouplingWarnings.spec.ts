import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCouplingWarnings from '@/components/molecules/GcCouplingWarnings.vue'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({ getRepositoryCoupling: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const PATH = 'src/a.ts'
const COMPANION = 'src/b.ts'
const REPO = '/repo'
const relation = { path: PATH, companion: COMPANION, support: 3, pathCommits: 4 }

function ready(missing = [relation], observedPaths = [PATH], unobservedPaths: string[] = []) {
  return { status: 'ok', data: { status: 'ready', windowCommits: 4,
    eligibleCommits: 4, observedPaths, unobservedPaths, relations: [relation], missing } }
}

function mountWarnings(paths = [PATH], context: 'review' | 'commit' = 'review', repoPath: string | null = REPO) {
  const pinia = createPinia()
  setActivePinia(pinia)
  return mount(GcCouplingWarnings, { props: { repoPath, paths, context }, global: { plugins: [pinia] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.getRepositoryCoupling.mockResolvedValue(ready())
})

describe('GcCouplingWarnings', () => {
  it('records a review warning without rendering it inline', async () => {
    const wrapper = mountWarnings()
    await flushPromises()
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith(REPO, [PATH])
    expect(wrapper.text()).toBe('')
    expect(useMessagesStore().items).toMatchObject([{ severity: 'warning', text: COUPLING_COPY.reviewWarning(PATH, COMPANION) }])
  })

  it('records a commit warning', async () => {
    const wrapper = mountWarnings([PATH], 'commit')
    await flushPromises()
    expect(wrapper.text()).toBe('')
    expect(useMessagesStore().items[0]?.text).toBe(COUPLING_COPY.commitWarning(PATH, COMPANION))
  })

  it('records a copied path and a missing companion separately', async () => {
    const copied = 'src/copied.ts'
    commands.getRepositoryCoupling.mockResolvedValue(ready([relation], [PATH], [copied]))
    const wrapper = mountWarnings([PATH, copied])
    await flushPromises()
    expect(wrapper.text()).toBe('')
    expect(useMessagesStore().items.map(item => item.text)).toEqual([
      COUPLING_COPY.reviewWarning(PATH, COMPANION), COUPLING_COPY.unobservedPath(copied),
    ])
  })

  it('does not publish when there is no missing companion', async () => {
    commands.getRepositoryCoupling.mockResolvedValue(ready([], [PATH, COMPANION]))
    mountWarnings([PATH, COMPANION])
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('records a typed scope refusal without rendering it inline', async () => {
    commands.getRepositoryCoupling.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } })
    const wrapper = mountWarnings()
    await flushPromises()
    expect(wrapper.text()).toBe('')
    expect(useMessagesStore().items.some(item => item.text.includes('not open in this session'))).toBe(true)
  })
})
