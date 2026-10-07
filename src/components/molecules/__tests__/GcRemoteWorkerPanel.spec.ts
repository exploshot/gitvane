import { mount, flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import GcRemoteWorkerPanel from '@/components/molecules/GcRemoteWorkerPanel.vue'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { WORKER_COPY, workerOutcomeLabel } from '@/constants/remoteWorkers'
import type { RemoteWorkerOutcome } from '@/types/generated/bindings'

beforeEach(() => { setActivePinia(createPinia()) })
it('tracks one private channel wait without inline progress', async () => {
  const workers = useRemoteWorkersStore()
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  const tasks = useBackgroundTasksStore()
  const begin = vi.spyOn(tasks, 'begin')
  const settle = vi.spyOn(tasks, 'settle')
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  expect(begin.mock.calls.filter(([start]) => start.subject === WORKER_COPY.waiting)).toHaveLength(1)
  expect(wrapper.text()).not.toContain(WORKER_COPY.waiting)
  const task = tasks.tasks.find(item => item.subject === WORKER_COPY.waiting)
  workers.subscriptionReady()
  await flushPromises()
  expect(settle).toHaveBeenCalledWith(task?.id)
  expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
})

it('fails the running background task when a worker frame is invalid', async () => {
  const workers = useRemoteWorkersStore()
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.subscriptionReady()
  workers.runs.repo = {
    origin: { endpoint: 'repo', sessionId: 'session', incarnation: 'incarnation', grantId: 'grant' },
    leaseId: '0123456789abcdef0123456789abcdef', sequence: 1, logs: [], bytes: 0,
    truncated: false, outcome: null, error: null,
  }
  const tasks = useBackgroundTasksStore()
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  const running = tasks.tasks.find(task => task.subject === WORKER_COPY.running)
  expect(running).toBeDefined()

  workers.runs.repo!.error = WORKER_COPY.invalid
  await flushPromises()

  expect(workers.runs.repo?.outcome).toBeNull()
  expect(tasks.tasks.some(task => task.id === running?.id)).toBe(false)
  expect(tasks.failures.filter(failure => failure.subject === WORKER_COPY.running))
    .toEqual([expect.objectContaining({ message: WORKER_COPY.invalid })])
  expect(wrapper.get('[role="alert"]').text()).toContain(WORKER_COPY.invalid)
  wrapper.unmount()
})

it.each([
  { kind: 'launchFailed' },
  { kind: 'signaled', signal: 9 },
  { kind: 'fenced' },
  { kind: 'exited', code: 1 },
] satisfies RemoteWorkerOutcome[])('fails the running background task for outcome $kind', async outcome => {
  const workers = useRemoteWorkersStore()
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.subscriptionReady()
  workers.runs.repo = {
    origin: { endpoint: 'repo', sessionId: 'session', incarnation: 'incarnation', grantId: 'grant' },
    leaseId: '0123456789abcdef0123456789abcdef', sequence: 1, logs: [], bytes: 0,
    truncated: false, outcome: null, error: null,
  }
  const tasks = useBackgroundTasksStore()
  const fail = vi.spyOn(tasks, 'fail')
  const settle = vi.spyOn(tasks, 'settle')
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  const running = tasks.tasks.find(task => task.subject === WORKER_COPY.running)
  expect(running).toBeDefined()

  workers.runs.repo!.outcome = outcome
  await flushPromises()

  expect(fail).toHaveBeenCalledWith(running?.id, workerOutcomeLabel(outcome), null)
  expect(settle).not.toHaveBeenCalledWith(running?.id)
  expect(tasks.failures).toEqual([expect.objectContaining({ message: workerOutcomeLabel(outcome) })])
  expect(tasks.tasks.some(task => task.id === running?.id)).toBe(false)
  wrapper.unmount()
})

it('keeps launch disabled before channel readiness and renders worker text without HTML', async () => {
  const store = useRemoteWorkersStore()
  vi.spyOn(store, 'loadProfiles').mockResolvedValue(undefined)
  store.profiles.repo = { sessionId: 'session', incarnation: 'incarnation', loading: false, error: null, profiles: [{ profileId: 'worker', label: 'Worker' }] }
  store.runs.repo = { origin: { endpoint: 'repo', sessionId: 'session', incarnation: 'incarnation', grantId: 'grant' }, leaseId: '0123456789abcdef0123456789abcdef', sequence: 1, logs: [{ sequence: 1, stream: 'stdout', text: '<img src=x onerror=alert(1)>', bytes: 30 }], bytes: 30, truncated: false, outcome: null, error: null }
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  await flushPromises()
  expect(wrapper.findAll('option')).toHaveLength(1)
  await wrapper.get('select').setValue('worker')
  await wrapper.get('textarea').setValue('task')
  expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('pre').text()).toContain('<img')
  expect(wrapper.find('img').exists()).toBe(false)
  store.subscriptionReady()
  await flushPromises()
  expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeUndefined()
  await wrapper.setProps({ blocked: true })
  expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
  expect(wrapper.text()).toContain(WORKER_COPY.busy)
  wrapper.unmount()
  expect(store.runs.repo?.logs).toHaveLength(1)
})

it('retains task text after refusal and clears only the successfully accepted unchanged draft', async () => {
  const store = useRemoteWorkersStore()
  vi.spyOn(store, 'loadProfiles').mockResolvedValue(undefined)
  const launch = vi.spyOn(store, 'launch').mockResolvedValueOnce(false).mockResolvedValueOnce(true)
  store.profiles.repo = { sessionId: 'session', incarnation: 'incarnation', loading: false, error: null, profiles: [{ profileId: 'worker', label: 'Worker' }] }
  store.subscriptionReady()
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  await flushPromises()
  expect(wrapper.findAll('option')).toHaveLength(1)
  await wrapper.get('select').setValue('worker')
  await wrapper.get('textarea').setValue('keep this task after refusal')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(launch).toHaveBeenCalledTimes(1)
  expect(launch).toHaveBeenLastCalledWith('repo', '/repo', 'worker', 'keep this task after refusal')
  expect(wrapper.get<HTMLTextAreaElement>('textarea').element.value).toBe('keep this task after refusal')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(launch).toHaveBeenCalledTimes(2)
  expect(wrapper.get<HTMLTextAreaElement>('textarea').element.value).toBe('')
  wrapper.unmount()
})
