import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCouplingWarnings from '@/components/organisms/GcCouplingWarnings.vue'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { MESSAGE_DEDUPE_WINDOW_MS } from '@/constants/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({ getRepositoryCoupling: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const PATH = 'src/a.ts'
const COMPANION = 'src/b.ts'
const REPO = '/repo'
const COUPLING_SELECTION_LIMIT = 512
const relation = { path: PATH, companion: COMPANION, support: 3, pathCommits: 4 }

function ready(missing = [relation], observedPaths = [PATH], unobservedPaths: string[] = []) {
  return { status: 'ok', data: { status: 'ready', windowCommits: 4,
    eligibleCommits: 4, observedPaths, unobservedPaths, relations: [relation], missing } }
}

function mountWarnings(paths = [PATH], context: 'review' | 'commit' = 'review', repoPath: string | null = REPO,
  pinia = createPinia()) {
  setActivePinia(pinia)
  return mount(GcCouplingWarnings, { props: { repoPath, paths, context }, global: { plugins: [pinia] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.getRepositoryCoupling.mockResolvedValue(ready())
})

describe('GcCouplingWarnings', () => {
  it.each(['review', 'commit'] as const)('renders a large %s selection as unavailable without a message', async context => {
    const paths = Array.from({ length: COUPLING_SELECTION_LIMIT + 1 }, (_, index) => `src/file-${index}.ts`)
    expect(paths).toHaveLength(COUPLING_SELECTION_LIMIT + 1)
    commands.getRepositoryCoupling.mockResolvedValue({ status: 'ok', data: { status: 'unavailable',
      reason: { selectionLimit: { selected: paths.length, limit: COUPLING_SELECTION_LIMIT } } } })
    const wrapper = mountWarnings(paths, context)
    await flushPromises()
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith(REPO, paths)
    expect(wrapper.get('[data-ui="coupling-selection-unavailable"]').text()).toBe(
      COUPLING_COPY.selectionLimit(paths.length, COUPLING_SELECTION_LIMIT))
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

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
      COUPLING_COPY.reviewWarning(PATH, COMPANION), COUPLING_COPY.unobservedPaths(1),
    ])
    expect(useMessagesStore().items[1]?.detail).toBe(copied)
  })

  it('collapses many unobserved paths into one message with every path in the detail', async () => {
    const unobserved = Array.from({ length: 12 }, (_, index) => `src/unknown-${index}.ts`)
    expect(unobserved.length).toBeGreaterThan(0)
    commands.getRepositoryCoupling.mockResolvedValue(ready([], [], unobserved))
    mountWarnings(unobserved)
    await flushPromises()
    const warnings = useMessagesStore().items
    expect(warnings.length).toBeGreaterThan(0)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.text).toBe(COUPLING_COPY.unobservedPaths(unobserved.length))
    expect(warnings[0]?.detail?.split('\n')).toEqual(unobserved)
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
    expect(useMessagesStore().items.filter(item => item.text.includes('not open in this session'))).toHaveLength(1)
  })

  it.each([
    { name: 'failure', response: { status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } }, text: 'Repository is not open in this session' },
    { name: 'missing companion', response: ready(), text: COUPLING_COPY.reviewWarning(PATH, COMPANION) },
  ])('keeps distinct $name messages when the same coupling consumer remounts after the window', async scenario => {
    commands.getRepositoryCoupling.mockResolvedValue(scenario.response)
    const pinia = createPinia()
    const first = mountWarnings([PATH], 'review', REPO, pinia)
    await flushPromises()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const timestamp = messages.items[0]?.timestamp
    if (timestamp === undefined) throw new Error('Missing coupling message')
    first.unmount()
    const now = vi.spyOn(Date, 'now').mockReturnValue(timestamp + MESSAGE_DEDUPE_WINDOW_MS + 1)
    const second = mountWarnings([PATH], 'review', REPO, pinia)
    await flushPromises()
    now.mockRestore()
    expect(commands.getRepositoryCoupling).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(2)
    expect(messages.items.map(item => item.text)).toEqual([scenario.text, scenario.text])
    expect(messages.items.map(item => item.count)).toEqual([1, 1])
    second.unmount()
  })

  it('settles a superseded coupling job when the reviewed file set becomes empty', async () => {
    let complete: ((value: ReturnType<typeof ready>) => void) | undefined
    commands.getRepositoryCoupling.mockReturnValue(new Promise<ReturnType<typeof ready>>(resolve => { complete = resolve }))
    const wrapper = mountWarnings()
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.length).toBeGreaterThan(0)
    await wrapper.setProps({ paths: [] })
    expect(tasks.tasks).toHaveLength(0)
    if (complete === undefined) throw new Error('Missing coupling request')
    complete(ready())
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })
})
