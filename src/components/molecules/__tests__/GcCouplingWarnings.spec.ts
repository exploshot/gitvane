import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCouplingWarnings from '@/components/molecules/GcCouplingWarnings.vue'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'

const commands = vi.hoisted(() => ({ getRepositoryCoupling: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const PATH = 'src/a.ts'
const COMPANION = 'src/b.ts'
const REPO = '/repo'
const relation = { path: PATH, companion: COMPANION, score: 0.75, support: 3, pathCommits: 4 }

function ready(missing = [relation]) {
  return { status: 'ok', data: { status: 'ready', windowCommits: 4,
    eligibleCommits: 4, relations: [relation], missing } }
}

function mountWarnings(paths = [PATH], context: 'review' | 'commit' = 'review') {
  return mount(GcCouplingWarnings, { props: { repoPath: REPO, paths, context },
    global: { plugins: [createPinia()] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.getRepositoryCoupling.mockResolvedValue(ready())
})

describe('GcCouplingWarnings', () => {
  it('warns in PR review when a coupled file is absent', async () => {
    const wrapper = mountWarnings()
    await flushPromises()
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith(REPO, [PATH])
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.reviewWarning(PATH, COMPANION))
  })

  it('warns in the commit composer about a missing staged companion', async () => {
    const wrapper = mountWarnings([PATH], 'commit')
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.commitWarning(PATH, COMPANION))
  })

  it('does not warn when the selected set includes the companion', async () => {
    commands.getRepositoryCoupling.mockResolvedValue(ready([]))
    const wrapper = mountWarnings([PATH, COMPANION])
    await flushPromises()
    expect(commands.getRepositoryCoupling).toHaveBeenCalledOnce()
    expect(wrapper.find('[data-ui="coupling"]').exists()).toBe(false)
  })

  it('shows a typed unavailable state for a path outside recent history', async () => {
    commands.getRepositoryCoupling.mockResolvedValue({ status: 'ok', data: { status: 'unavailable', reason: 'path' } })
    const wrapper = mountWarnings()
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.unavailable)
  })

  it('renders a typed unavailable state for a missing repository', async () => {
    const wrapper = mountWarnings()
    await wrapper.setProps({ repoPath: null })
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.unavailable)
  })
})
