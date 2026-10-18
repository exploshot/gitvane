import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRemoteDiscoveryOperationsStore } from '@/stores/remoteDiscoveryOperations'
import { useToastStore } from '@/stores/toasts'
import type { IpcError, Result, SshConfigHosts } from '@/types/generated/bindings'

const { listSshConfigHosts } = vi.hoisted(() => ({ listSshConfigHosts: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { listSshConfigHosts } }))

const { useSshConfigHosts } = await import('@/composables/useSshConfigHosts')

function ok(data: SshConfigHosts): Result<SshConfigHosts, IpcError> {
  return { status: 'ok', data }
}

beforeEach(() => {
  setActivePinia(createPinia())
  listSshConfigHosts.mockReset()
})
afterEach(() => { vi.restoreAllMocks() })

describe('useSshConfigHosts', () => {
  it('starts idle and transitions through loading to loaded with the returned hosts', async () => {
    const hosts = [{ alias: 'box', hostname: 'box.example.com', user: 'ada', port: 2222 }]
    let resolvePending: (value: Result<SshConfigHosts, IpcError>) => void = () => {}
    listSshConfigHosts.mockReturnValue(new Promise((resolve) => { resolvePending = resolve }))
    const sshHosts = useSshConfigHosts()
    expect(sshHosts.state.value).toBe('idle')

    const pending = sshHosts.load()
    expect(sshHosts.state.value).toBe('loading')

    resolvePending(ok({ schemaVersion: 1, hosts }))
    await pending

    expect(sshHosts.state.value).toBe('loaded')
    expect(sshHosts.hosts.value).toEqual(hosts)
    expect(sshHosts.error.value).toBeNull()
  })

  it('surfaces a typed ssh_config read failure distinctly from an empty result', async () => {
    const failure: IpcError = { code: 'ssh_config', message: 'permission denied reading ~/.ssh/config' }
    listSshConfigHosts.mockResolvedValue({ status: 'error', error: failure })
    const listHosts = vi.spyOn(useRemoteDiscoveryOperationsStore(), 'listHosts')
    const sshHosts = useSshConfigHosts()

    await sshHosts.load()

    expect(sshHosts.state.value).toBe('error')
    expect(sshHosts.error.value).toBe(failure.message)
    expect(sshHosts.hosts.value).toEqual([])
    expect(listHosts).toHaveBeenCalledOnce()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ identity: { kind: 'remote-connect', subject: REMOTE_CONNECT_COPY.hostsIdentity },
      failure: { code: failure.code }, text: failure.message })
    expect(messages[0]?.action).toBeDefined()
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
  })

  it('publishes a delayed host failure to the owning Pinia after the active Pinia changes', async () => {
    const owner = createPinia()
    setActivePinia(owner)
    let finishHosts: (value: Result<SshConfigHosts, IpcError>) => void = () => {}
    listSshConfigHosts.mockReturnValue(new Promise(resolve => { finishHosts = resolve }))
    const sshHosts = useSshConfigHosts()

    const pending = sshHosts.load()
    const other = createPinia()
    setActivePinia(other)
    finishHosts({ status: 'error', error: { code: 'ssh_config', message: 'Access denied' } })
    await pending

    const ownerMessages = useMessagesStore(owner).items
    expect(ownerMessages).toHaveLength(1)
    expect(ownerMessages[0]?.text).toBe('Access denied')
    expect(useMessagesStore(other).items).toHaveLength(0)
  })

  it('retries the host listing from its message and clears the failure after recovery', async () => {
    listSshConfigHosts.mockResolvedValueOnce({ status: 'error', error: { code: 'ssh_config', message: 'Access denied' } })
      .mockResolvedValueOnce(ok({ schemaVersion: 1, hosts: [{ alias: 'box', hostname: null, user: null, port: null }] }))
    const sshHosts = useSshConfigHosts()
    await sshHosts.load()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(1)

    await messages.items[0]?.action?.run()
    expect(listSshConfigHosts).toHaveBeenCalledTimes(2)
    expect(sshHosts.state.value).toBe('loaded')
    expect(sshHosts.hosts.value).toHaveLength(1)
    expect(messages.items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('reports an absent config as an empty, readable list, not an error', async () => {
    listSshConfigHosts.mockResolvedValue(ok({ schemaVersion: 1, hosts: [] }))
    const sshHosts = useSshConfigHosts()

    await sshHosts.load()

    expect(sshHosts.state.value).toBe('loaded')
    expect(sshHosts.hosts.value).toEqual([])
    expect(sshHosts.error.value).toBeNull()
  })

  it('falls back to the generic read-failure copy when the command invocation rejects', async () => {
    listSshConfigHosts.mockRejectedValue(new Error())
    const sshHosts = useSshConfigHosts()

    await sshHosts.load()

    expect(sshHosts.state.value).toBe('error')
    expect(sshHosts.error.value).toBe(REMOTE_CONNECT_COPY.hostsReadFailed)
  })

  it('re-fetches on every call, overwriting a previous result', async () => {
    listSshConfigHosts.mockResolvedValueOnce(ok({ schemaVersion: 1, hosts: [{ alias: 'first', hostname: null, user: null, port: null }] }))
    const sshHosts = useSshConfigHosts()
    await sshHosts.load()
    expect(sshHosts.hosts.value).toHaveLength(1)

    listSshConfigHosts.mockResolvedValueOnce(ok({ schemaVersion: 1, hosts: [] }))
    await sshHosts.load()
    expect(sshHosts.hosts.value).toHaveLength(0)
    expect(listSshConfigHosts).toHaveBeenCalledTimes(2)
  })

  it('keeps the latest request when an earlier host list resolves later', async () => {
    let resolveOlder!: (value: Result<SshConfigHosts, IpcError>) => void
    listSshConfigHosts.mockReturnValueOnce(new Promise(resolve => { resolveOlder = resolve }))
    const recentHosts = [{ alias: 'recent', hostname: null, user: null, port: null }]
    listSshConfigHosts.mockResolvedValueOnce(ok({ schemaVersion: 1, hosts: recentHosts }))
    const sshHosts = useSshConfigHosts()

    const older = sshHosts.load()
    await sshHosts.load()
    resolveOlder(ok({ schemaVersion: 1, hosts: [{ alias: 'stale', hostname: null, user: null, port: null }] }))
    await older

    expect(sshHosts.state.value).toBe('loaded')
    expect(sshHosts.hosts.value).toEqual(recentHosts)
    expect(sshHosts.error.value).toBeNull()
  })
})
