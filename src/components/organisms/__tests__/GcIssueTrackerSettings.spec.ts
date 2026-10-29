import { createPinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIssueTrackerSettings from '@/components/organisms/GcIssueTrackerSettings.vue'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useMessagesStore } from '@/stores/messages'
import { ISSUE_TRACKER_COPY as copy } from '@/constants/issueTracker'
import { CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS, CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { useProvidersStore } from '@/stores/providers'
import { retryCredentialStore } from '@/api/credentialStore'
const ipc = vi.hoisted(() => ({ listIssueTrackerConnections: vi.fn(), getIssueTrackerBindings: vi.fn(), connectIssueTracker: vi.fn(), connectJiraIssueTracker: vi.fn() }))
vi.mock('@/api/credentialStore', () => ({ retryCredentialStore: vi.fn(async (reload: () => void | Promise<void>) => { await reload() }) }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))
enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers() })
beforeEach(() => {
  setActivePinia(createPinia()); vi.resetAllMocks()
  vi.mocked(retryCredentialStore).mockImplementation(async reload => { await reload() })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
})
it('clears the password before awaiting IPC and renders partial setup as a recoverable warning', async () => {
  let resolve!: (value: unknown) => void
  ipc.connectIssueTracker.mockImplementation(() => new Promise(done => { resolve = done }))
  const wrapper = mount(GcIssueTrackerSettings)
  const fields = wrapper.findAll('form input')
  expect(fields).toHaveLength(3)
  await fields[0].setValue('Work'); await fields[1].setValue('https://tracker.example/')
  await fields[2].setValue('private-test-token'); await wrapper.get('form').trigger('submit')
  expect((fields[2].element as HTMLInputElement).value).toBe('')
  expect(ipc.connectIssueTracker).toHaveBeenCalledWith(expect.objectContaining({ label: 'Work' }), 'private-test-token')
  const connection = ipc.connectIssueTracker.mock.calls[0][0]
  resolve({ status: 'ok', data: { kind: 'partial', connection, credentials: 'saved', metadataError: { code: 'store', message: 'Disk full' }, cleanupError: null } })
  await flushPromises()
  const published = useMessagesStore().items.filter(item => item.text === copy.partial && item.detail === 'Disk full')
  expect(published).toHaveLength(1)
  expect(published[0]?.count).toBe(1)
  expect(wrapper.text()).not.toContain(copy.connected)
  expect(wrapper.findAll('button').some(button => button.text() === copy.cleanup)).toBe(true)
  expect(JSON.stringify(useIssueTrackerStore().$state)).not.toContain('private-test-token')
})
it('publishes one required field failure from the mounted settings consumer', async () => {
  const wrapper = mount(GcIssueTrackerSettings)
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  const published = useMessagesStore().items.filter(item => item.text === copy.required)
  expect(published).toHaveLength(1)
  expect(published[0]?.count).toBe(1)
})
it('publishes one missing Jira email failure from the mounted settings consumer', async () => {
  const wrapper = mount(GcIssueTrackerSettings)
  await wrapper.findAll('form select')[1]!.setValue('jira')
  const fields = wrapper.findAll('form input')
  await fields[0]!.setValue('Jira')
  await fields[1]!.setValue('https://fixture.atlassian.net/')
  await fields[3]!.setValue('fixture-token')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  const published = useMessagesStore().items.filter(item => item.text === copy.emailRequired)
  expect(published).toHaveLength(1)
  expect(published[0]?.count).toBe(1)
})
it('publishes one invalid prefix failure from the mounted settings consumer', async () => {
  const wrapper = mount(GcIssueTrackerSettings)
  const tracker = useIssueTrackerStore()
  tracker.repoPath = '/repo'
  tracker.connections = [{ connectionId: 'connection-a', label: 'A', baseUrl: 'https://a.example', source: 'youTrack' }]
  await flushPromises()
  await wrapper.get('article input').setValue('A,,B')
  const bind = wrapper.findAll('article button').find(button => button.text() === copy.bind)
  if (bind === undefined) throw new Error('Missing prefix action')
  await bind.trigger('click')
  await flushPromises()
  const published = useMessagesStore().items.filter(item => item.text === copy.invalidPrefixes)
  expect(published).toHaveLength(1)
  expect(published[0]?.count).toBe(1)
})
it('publishes one tracker load failure from the mounted settings consumer', async () => {
  mount(GcIssueTrackerSettings)
  const error = { code: 'ipc', message: 'Tracker unavailable' }
  ipc.listIssueTrackerConnections.mockResolvedValueOnce({ status: 'error', error })
  await useIssueTrackerStore().load()
  await flushPromises()
  const published = useMessagesStore().items.filter(item => item.text === `${error.code}: ${error.message}`)
  expect(published).toHaveLength(1)
  expect(published[0]?.count).toBe(1)
})
it('clears a typed token when repository context changes', async () => {
  const wrapper = mount(GcIssueTrackerSettings)
  await wrapper.get('input[type=password]').setValue('secret')
  useIssueTrackerStore().setRepository('/different'); await flushPromises()
  expect((wrapper.get('input[type=password]').element as HTMLInputElement).value).toBe('')
})
it('connects Jira Cloud with an account email and clears the token before IPC settles', async () => {
  let resolve!: (value: unknown) => void
  ipc.connectJiraIssueTracker.mockImplementation(() => new Promise(done => { resolve = done }))
  const wrapper = mount(GcIssueTrackerSettings)
  await wrapper.findAll('form select')[1]!.setValue('jira')
  const fields = wrapper.findAll('form input')
  await fields[0]!.setValue('Jira')
  await fields[1]!.setValue('https://fixture.atlassian.net/')
  await fields[2]!.setValue('fixture@example.com')
  await fields[3]!.setValue('fixture-token')
  await wrapper.get('form').trigger('submit')
  expect((fields[3]!.element as HTMLInputElement).value).toBe('')
  expect(ipc.connectJiraIssueTracker).toHaveBeenCalledWith(
    expect.objectContaining({ source: 'jira', baseUrl: 'https://fixture.atlassian.net/' }),
    'fixture@example.com', 'fixture-token')
  const connection = ipc.connectJiraIssueTracker.mock.calls[0]![0]
  resolve({ status: 'ok', data: { kind: 'connected', connection } })
  await flushPromises()
  expect(JSON.stringify(useIssueTrackerStore().$state)).not.toContain('fixture-token')
})
it('preserves an unsaved prefix draft when connection data refreshes', async () => {
  const wrapper = mount(GcIssueTrackerSettings)
  const tracker = useIssueTrackerStore()
  tracker.repoPath = '/repo'
  tracker.connections = [
    { connectionId: 'connection-a', label: 'A', baseUrl: 'https://a.example', source: 'youTrack' },
  ]
  tracker.bindings = [{ repositoryPath: '/repo', connectionId: 'connection-a', prefixes: ['OLD'] }]
  await flushPromises()
  const prefix = wrapper.get<HTMLInputElement>('article input')
  await prefix.setValue('LOCAL')
  tracker.connections = [
    ...tracker.connections,
    { connectionId: 'connection-b', label: 'B', baseUrl: 'https://b.example', source: 'youTrack' },
  ]
  await flushPromises()
  expect(prefix.element.value).toBe('LOCAL')
})
it('loads repository-specific prefixes after a repository switch', async () => {
  const wrapper = mount(GcIssueTrackerSettings)
  const tracker = useIssueTrackerStore()
  tracker.repoPath = '/first'
  tracker.connections = [{ connectionId: 'connection-a', label: 'A', baseUrl: 'https://a.example', source: 'youTrack' }]
  tracker.bindings = [{ repositoryPath: '/first', connectionId: 'connection-a', prefixes: ['FIRST'] }]
  await flushPromises()
  const prefix = wrapper.get<HTMLInputElement>('article input')
  await prefix.setValue('UNSAVED')

  tracker.repoPath = '/second'
  tracker.bindings = [{ repositoryPath: '/second', connectionId: 'connection-a', prefixes: ['SECOND'] }]
  await flushPromises()

  expect(prefix.element.value).toBe('SECOND')
})
it('replays a credential-pending connect when the window regains focus', async () => {
  vi.useFakeTimers()
  vi.spyOn(useProvidersStore(), 'loadAccounts').mockResolvedValue()
  ipc.connectIssueTracker
    .mockResolvedValueOnce({ status: 'error', error: { code: CREDENTIAL_STORE_PENDING_CODE, message: 'Approve keychain access' } })
    .mockImplementationOnce(async (connection: unknown) => ({ status: 'ok', data: { kind: 'connected', connection } }))
  const wrapper = mount(GcIssueTrackerSettings)
  const fields = wrapper.findAll('form input')
  await fields[0]!.setValue('Work'); await fields[1]!.setValue('https://tracker.example/')
  await fields[2]!.setValue('private-test-token'); await wrapper.get('form').trigger('submit')
  await flushPromises()
  const tracker = useIssueTrackerStore()
  expect(tracker.credentialWaiting).toBe(true)
  expect(useMessagesStore().items).toHaveLength(0)
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  await flushPromises()
  expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(2)
  expect(ipc.connectIssueTracker.mock.calls[1]![1]).toBe('private-test-token')
  expect(tracker.credentialWaiting).toBe(false)
})
