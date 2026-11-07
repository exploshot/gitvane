import { useMessagesStore } from '@/stores/messages'
import { mount, flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import GcRemoteWorkerPanel from '@/components/organisms/GcRemoteWorkerPanel.vue'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { WORKER_COPY } from '@/constants/remoteWorkers'
import { commands } from '@/api/ipcCommands'
import type { RemoteWorkerOutcome } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

beforeEach(() => {
  setActivePinia(createPinia())
  useRemoteConnectionsStore().connections.repo = {
    endpoint: 'repo', host: 'host', user: null, port: 22, path: '/repo', label: 'Repo',
    sessionId: 'session', incarnation: 'incarnation', daemonVersion: 'version',
    resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
  }
})
it('publishes one profile load failure from the store with the panel mounted', async () => {
  const list = vi.spyOn(commands, 'listRemoteWorkerProfiles').mockRejectedValueOnce(new Error('profiles unavailable'))
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  await flushPromises()
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]?.text).toBe(WORKER_COPY.failed)
  expect(messages[0]?.count).toBe(1)
  wrapper.unmount()
  list.mockRestore()
})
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

it('publishes one invalid worker frame through its store task with the consumer mounted', async () => {
  const workers = useRemoteWorkersStore()
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.subscriptionReady()
  workers.runs.repo = {
    origin: { endpoint: 'repo', sessionId: 'session', incarnation: 'incarnation', grantId: 'grant' },
    leaseId: '0123456789abcdef0123456789abcdef', sequence: 1, logs: [], bytes: 0,
    truncated: false, outcome: null, error: null,
  }
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  const tasks = useBackgroundTasksStore()
  workers.taskIds.repo = tasks.begin({ kind: 'component-progress', repoPath: '/repo',
    subject: WORKER_COPY.running, identityKey: 'repo' })

  workers.runs.repo!.error = WORKER_COPY.invalid
  workers.finishTask('repo', workers.runs.repo!)
  await flushPromises()

  expect(workers.runs.repo?.outcome).toBeNull()
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  const published = useMessagesStore().items.filter(item => item.text === WORKER_COPY.invalid)
  expect(published).toHaveLength(1)
  expect(published[0]?.count).toBe(1)
  wrapper.unmount()
})

it.each([
  { kind: 'launchFailed' },
  { kind: 'signaled', signal: 9 },
  { kind: 'fenced' },
  { kind: 'exited', code: 1 },
] satisfies RemoteWorkerOutcome[])('renders worker outcome $kind without settling a task', async outcome => {
  const workers = useRemoteWorkersStore()
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.subscriptionReady()
  workers.runs.repo = {
    origin: { endpoint: 'repo', sessionId: 'session', incarnation: 'incarnation', grantId: 'grant' },
    leaseId: '0123456789abcdef0123456789abcdef', sequence: 1, logs: [], bytes: 0,
    truncated: false, outcome: null, error: null,
  }
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  expect(useBackgroundTasksStore().tasks.some(task => task.subject === WORKER_COPY.running)).toBe(false)

  workers.runs.repo!.outcome = outcome
  await flushPromises()

  expect(wrapper.find('[role="status"]').exists()).toBe(false)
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

it.each(['missing', 'failedVerification'] as const)('labels contained tasks unavailable after %s approval', async status => {
  useRemoteConnectionsStore().connections.repo = {
    endpoint: 'repo', host: 'host', user: null, port: 22, path: '/repo', label: 'Repo',
    sessionId: 'session', incarnation: 'incarnation', daemonVersion: 'version',
    resourceBundleStatus: status, stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
  }
  const workers = useRemoteWorkersStore()
  const loadProfiles = vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.subscriptionReady()
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  expect(wrapper.get('[data-ui="remote-worker.unavailable"]').text()).toContain('unavailable')
  if (status === 'missing') expect(loadProfiles).toHaveBeenCalledWith('repo')
  else expect(loadProfiles).not.toHaveBeenCalled()
  expect(wrapper.find('form').exists()).toBe(false)
  wrapper.unmount()
})

it('offers a contained task request with a missing local bundle so provisioning can retry', async () => {
  const connection = useRemoteConnectionsStore().connections.repo
  if (connection === undefined) throw new Error('connection fixture missing')
  connection.resourceBundleStatus = 'missing'
  const workers = useRemoteWorkersStore()
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.profiles.repo = { sessionId: 'session', incarnation: 'incarnation', loading: false,
    error: null, profiles: [{ profileId: 'worker', label: 'Worker' }] }
  workers.subscriptionReady()
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: 'repo', worktreePath: '/repo', blocked: false } })
  await flushPromises()
  await wrapper.get('select').setValue('worker')
  await wrapper.get('textarea').setValue('task')
  expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeUndefined()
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
  store.bundleUnavailable.repo = true
  await flushPromises()
  expect(wrapper.get<HTMLTextAreaElement>('textarea').element.value).toBe('keep this task after refusal')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(launch).toHaveBeenCalledTimes(2)
  expect(wrapper.get<HTMLTextAreaElement>('textarea').element.value).toBe('')
  wrapper.unmount()
})
