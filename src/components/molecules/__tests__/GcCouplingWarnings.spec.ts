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
const relation = { path: PATH, companion: COMPANION, support: 3, pathCommits: 4 }

function ready(missing = [relation], observedPaths = [PATH], unobservedPaths: string[] = [], relations = [relation]) {
  return { status: 'ok', data: { status: 'ready', windowCommits: 4,
    eligibleCommits: 4, observedPaths, unobservedPaths, relations, missing } }
}

function mountWarnings(paths = [PATH], context: 'review' | 'commit' = 'review', repoPath: string | null = REPO) {
  return mount(GcCouplingWarnings, { props: { repoPath, paths, context },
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
    commands.getRepositoryCoupling.mockResolvedValue(ready([], [PATH, COMPANION]))
    const wrapper = mountWarnings([PATH, COMPANION])
    await flushPromises()
    expect(commands.getRepositoryCoupling).toHaveBeenCalledOnce()
    expect(wrapper.find('[data-ui="coupling"]').exists()).toBe(false)
  })

  it('shows a typed unobserved state for a path outside recent history', async () => {
    commands.getRepositoryCoupling.mockResolvedValue(ready([], [], [PATH], []))
    const wrapper = mountWarnings()
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unobserved')
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.unobservedPath(PATH))
  })

  it('keeps known warnings alongside an unobserved copied path', async () => {
    const copied = 'src/copied.ts'
    commands.getRepositoryCoupling.mockResolvedValue(ready([relation], [PATH], [copied]))
    const wrapper = mountWarnings([PATH, copied])
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('partial')
    expect(wrapper.get('[data-ui="coupling"]').text()).toContain(COUPLING_COPY.reviewWarning(PATH, COMPANION))
    expect(wrapper.get('[data-ui="coupling"]').text()).toContain(COUPLING_COPY.unobservedPath(copied))
  })

  it('renders a typed unavailable state for a missing repository', async () => {
    const wrapper = mountWarnings()
    await wrapper.setProps({ repoPath: null })
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.unavailable)
  })

  it('renders unavailable when the repository and file list are both missing', async () => {
    const wrapper = mountWarnings([], 'review', null)
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.unavailable)
    expect(commands.getRepositoryCoupling).not.toHaveBeenCalled()
  })

  it('renders unavailable when a ready response omits selected path coverage', async () => {
    commands.getRepositoryCoupling.mockResolvedValue(ready([], []))
    const wrapper = mountWarnings()
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
    expect(wrapper.get('[data-ui="coupling"]').text()).toBe(COUPLING_COPY.unavailable)
  })

  it('keeps a typed unavailable result visible while a changed path set loads', async () => {
    commands.getRepositoryCoupling.mockResolvedValueOnce({ status: 'ok', data: { status: 'unavailable', reason: 'repository' } })
      .mockImplementationOnce(() => new Promise<unknown>(() => {}))
    const wrapper = mountWarnings()
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
    await wrapper.setProps({ paths: [PATH, COMPANION] })
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('unavailable')
  })

  it('shows a typed coupling scope refusal as an error', async () => {
    commands.getRepositoryCoupling.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } })
    const wrapper = mountWarnings()
    await flushPromises()
    expect(wrapper.get('[data-ui="coupling"]').attributes('data-state')).toBe('error')
    expect(wrapper.get('[data-ui="coupling"] [role="alert"]').text()).toContain('not open in this session')
  })
})
