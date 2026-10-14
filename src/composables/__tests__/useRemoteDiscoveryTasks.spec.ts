import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'

import { useRemoteDirectoryBrowser } from '@/composables/useRemoteDirectoryBrowser'
import { useSshConfigHosts } from '@/composables/useSshConfigHosts'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const mockCommands = vi.hoisted(() => ({
  listSshConfigHosts: vi.fn(),
  listRemoteDirectory: vi.fn(),
}))

vi.mock('@/api/ipcCommands', () => ({ commands: mockCommands }))

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

afterEach(() => { vi.useRealTimers() })

function deferred<T>() {
  let resolve: (value: T) => void = () => {}
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}

it('tracks host discovery and uncached directory listings as distinct tasks', async () => {
  const scope = effectScope()
  const { hosts, browser } = scope.run(() => ({
    hosts: useSshConfigHosts(),
    browser: useRemoteDirectoryBrowser(),
  }))!
  const hostResult = deferred<Awaited<ReturnType<typeof mockCommands.listSshConfigHosts>>>()
  const directoryResult = deferred<Awaited<ReturnType<typeof mockCommands.listRemoteDirectory>>>()
  mockCommands.listSshConfigHosts.mockReturnValue(hostResult.promise)
  mockCommands.listRemoteDirectory.mockReturnValue(directoryResult.promise)

  const hostRequest = hosts.load()
  const directoryRequest = browser.list({ host: 'box-96core', user: null, port: 22 }, '/home')
  const tasks = useBackgroundTasksStore()

  expect(tasks.tasks).toHaveLength(2)
  expect(tasks.tasks.map(task => task.subject)).toEqual([
    REMOTE_CONNECT_COPY.hostsTask,
    REMOTE_CONNECT_COPY.pickerTask,
  ])
  expect(tasks.tasks.some(task => task.phase === 'running'
    && task.subject === REMOTE_CONNECT_COPY.pickerTask)).toBe(true)

  hostResult.resolve({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
  directoryResult.resolve({ status: 'ok', data: { schemaVersion: 1, path: '/home', truncated: false, entries: [] } })
  await Promise.all([hostRequest, directoryRequest])

  expect(tasks.tasks).toHaveLength(0)
  scope.stop()
})

it('abandons pending host and directory tasks when their owners reset', async () => {
  const scope = effectScope()
  const { hosts, browser } = scope.run(() => ({
    hosts: useSshConfigHosts(),
    browser: useRemoteDirectoryBrowser(),
  }))!
  const hostResult = deferred<Awaited<ReturnType<typeof mockCommands.listSshConfigHosts>>>()
  const directoryResult = deferred<Awaited<ReturnType<typeof mockCommands.listRemoteDirectory>>>()
  mockCommands.listSshConfigHosts.mockReturnValue(hostResult.promise)
  mockCommands.listRemoteDirectory.mockReturnValue(directoryResult.promise)

  const hostRequest = hosts.load()
  const directoryRequest = browser.list({ host: 'box-96core', user: null, port: 22 }, '/home')
  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks).toHaveLength(2)

  hosts.reset()
  browser.reset()
  expect(tasks.tasks).toHaveLength(0)

  hostResult.resolve({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
  directoryResult.resolve({ status: 'ok', data: { schemaVersion: 1, path: '/home', truncated: false, entries: [] } })
  await Promise.all([hostRequest, directoryRequest])

  expect(hosts.state.value).toBe('idle')
  expect(browser.state.value).toBe('idle')
  expect(tasks.tasks).toHaveLength(0)
  scope.stop()
})

it('publishes host failures and preserves directory failure identity and message', async () => {
  const scope = effectScope()
  const { hosts, browser } = scope.run(() => ({
    hosts: useSshConfigHosts(),
    browser: useRemoteDirectoryBrowser(),
  }))!
  mockCommands.listSshConfigHosts.mockResolvedValue({
    status: 'error', error: { code: 'ssh_config', message: 'permission denied' },
  })
  mockCommands.listRemoteDirectory.mockResolvedValue({
    status: 'error', error: { code: 'remote_directory', message: 'directory unavailable' },
  })

  await hosts.load()
  await browser.list({ host: 'box-96core', user: null, port: 22 }, '/home')

  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(messages.items.some(item => item.text === 'permission denied')).toBe(true)
  expect(tasks.failures).toHaveLength(2)
  expect(tasks.failures.map(failure => failure.subject)).toEqual([
    REMOTE_CONNECT_COPY.pickerTask,
    REMOTE_CONNECT_COPY.hostsTask,
  ])
  expect(tasks.failures[0]?.message).toBe('directory unavailable')
  expect(tasks.failures[0]?.identityKey).toContain('box-96core')
  scope.stop()
})
