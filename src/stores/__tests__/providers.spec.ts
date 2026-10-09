import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import * as providerMappingCache from '@/composables/providerRepositoryMappingCache'
import { PROVIDER_COPY } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import { useToastStore } from '@/stores/toasts'
import type { ProviderAccountView } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(), getProviderIssue: vi.fn(), connectProvider: vi.fn(), disconnectProvider: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const connectRequest = { kind: 'gitHub', deployment: 'cloud', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com',
  token: 'fixture-token-not-a-live-secret', tokenKind: 'personalAccess', proxy: null, trustedRootPem: null } as const

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
})
afterEach(() => { vi.restoreAllMocks() })

describe('provider accounts', () => {
  it('routes provider issue lookup through the generated IPC command', async () => {
    const store = useProvidersStore()
    const repository = { connectionId: account.connectionId, remoteId: '42', fullPath: 'owner/repo',
      webUrl: 'https://github.com/owner/repo', canWrite: true }
    const issue = { number: 973, id: '973', title: 'Fix issue', author: 'reviewer', state: 'open', assignee: null,
      assignees: [], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/973' }
    commands.getProviderIssue.mockResolvedValue({ status: 'ok', data: issue })

    await expect(store.getIssue(repository, 973)).resolves.toEqual({ status: 'ok', data: issue })

    expect(commands.getProviderIssue).toHaveBeenCalledWith(repository, 973)
  })

  it.each(['error result', 'IPC rejection'] as const)('maps account restoration %s to safe copy', async failure => {
    const store = useProvidersStore()
    const toasts = useToastStore()
    if (failure === 'error result') {
      commands.listProviderAccounts.mockResolvedValueOnce({
        status: 'error', error: { code: 'store', message: 'provider_profiles table read failed: disk detail' },
      })
    } else {
      commands.listProviderAccounts.mockRejectedValueOnce(new Error('provider_profiles table read failed: disk detail'))
    }

    await store.loadAccounts()

    expect(store.error).toBe(PROVIDER_COPY.operationFailed)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(toasts.items[0]?.message).toBe(PROVIDER_COPY.operationFailed)
    expect(toasts.items[0]?.message).not.toContain('provider_profiles')
  })

  it('clears the prior account restoration failure after a successful retry', async () => {
    const store = useProvidersStore()
    const toasts = useToastStore()
    commands.listProviderAccounts.mockRejectedValueOnce(new Error('provider_profiles table read failed: disk detail'))

    await store.loadAccounts()
    expect(store.error).toBe(PROVIDER_COPY.operationFailed)
    expect(toasts.items).toHaveLength(1)

    await store.loadAccounts()

    expect(store.error).toBeNull()
    expect(store.accounts).toEqual([account])
    expect(toasts.items).toHaveLength(0)
  })

  it('retains only the latest account restoration result and its loading state', async () => {
    const store = useProvidersStore()
    let first!: (value: unknown) => void
    let second!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(resolve => { first = resolve }))
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(resolve => { second = resolve }))
    const older = store.loadAccounts()
    const newer = store.loadAccounts()
    expect(store.accountsLoading).toBe(true)
    const unavailable = { connectionId: account.connectionId, detail: 'Permission denied', canDisconnect: true }
    second({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    await newer
    expect(store.accountsLoading).toBe(false)
    expect(store.unavailable).toEqual([unavailable])
    first({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    await older
    expect(store.accounts).toHaveLength(0)
    expect(store.unavailable).toEqual([unavailable])
    expect(store.accountsLoading).toBe(false)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
  })

  it.each(['keychain failure', 'profile removal failure', 'IPC rejection'] as const)('reconciles accounts after %s while preserving the disconnect diagnostic', async failure => {
    const store = useProvidersStore()
    await store.loadAccounts()
    expect(store.accounts).toHaveLength(1)
    const diagnostic = failure === 'keychain failure' ? 'OS credential store could not remove the API credential'
      : failure === 'profile removal failure' ? 'Credential removed, but profile removal failed; retry disconnect' : 'IPC connection was lost'
    const unavailable = { connectionId: account.connectionId, detail: diagnostic, canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    if (failure === 'IPC rejection') commands.disconnectProvider.mockRejectedValueOnce(new Error(diagnostic))
    else commands.disconnectProvider.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: diagnostic } })
    await store.disconnect(account.connectionId)
    expect(commands.disconnectProvider).toHaveBeenCalledWith(account.connectionId)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(store.accounts).toEqual([])
    expect(store.unavailable).toEqual([unavailable])
    expect(store.error).toBe(diagnostic)
    expect(store.busy).toBe(false)
  })

  it('keeps usable saved accounts visible alongside credential restoration failures', async () => {
    const store = useProvidersStore()
    const unavailable = { connectionId: 'gitlab|https://gitlab.com:443/api/v4|2', detail: 'API credential is not connected', canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [unavailable] } })
    await store.loadAccounts()
    expect(store.accounts).toHaveLength(1)
    expect(store.unavailable).toEqual([unavailable])
    commands.disconnectProvider.mockResolvedValue({ status: 'ok', data: null })
    await store.disconnect(unavailable.connectionId)
    expect(commands.disconnectProvider).toHaveBeenCalledWith(unavailable.connectionId)
    expect(store.accounts).toHaveLength(1)
    expect(store.unavailable).toHaveLength(0)
  })

  it('connects an account through IPC and never stores access tokens in Pinia', async () => {
    const store = useProvidersStore()
    const invalidate = vi.spyOn(providerMappingCache, 'invalidateProviderMapping')
    commands.connectProvider.mockResolvedValue({ status: 'ok', data: account })
    expect(await store.connect(connectRequest)).toBe(true)
    expect(commands.connectProvider).toHaveBeenCalledTimes(1)
    expect(store.accounts).toHaveLength(1)
    expect(store.accountChangeRevision).toBe(1)
    expect(invalidate).toHaveBeenCalledTimes(1)
    expect(JSON.stringify(store.$state)).not.toContain(connectRequest.token)
  })

  it('applies a successful connect after a later account load finishes first', async () => {
    const store = useProvidersStore()
    let resolveConnect!: (value: unknown) => void
    commands.connectProvider.mockImplementationOnce(() => new Promise(resolve => { resolveConnect = resolve }))
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [] } })

    const connecting = store.connect(connectRequest)
    await store.loadAccounts()
    expect(store.accounts).toEqual([])
    resolveConnect({ status: 'ok', data: account })

    expect(await connecting).toBe(true)
    expect(store.accounts).toEqual([account])
  })

  it('reconciles a connect that persists after disconnect completes', async () => {
    const store = useProvidersStore()
    let resolveConnect!: (value: unknown) => void
    commands.connectProvider.mockImplementationOnce(() => new Promise(resolve => { resolveConnect = resolve }))
    let connected = false
    commands.disconnectProvider.mockImplementationOnce(async () => {
      connected = false
      return { status: 'ok', data: null }
    })
    commands.listProviderAccounts.mockImplementation(() => Promise.resolve({
      status: 'ok', data: { accounts: connected ? [account] : [], unavailable: [] },
    }))

    const connecting = store.connect(connectRequest)
    await store.disconnect(account.connectionId)
    connected = true
    resolveConnect({ status: 'ok', data: account })

    expect(await connecting).toBe(true)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(store.accounts).toEqual([account])
    expect(store.unavailable).toEqual([])
  })

  it('reconciles a disconnect response delayed until after a newer connect', async () => {
    const store = useProvidersStore()
    store.accounts = [account]
    let resolveDisconnect!: (value: unknown) => void
    commands.disconnectProvider.mockImplementationOnce(() => new Promise(resolve => { resolveDisconnect = resolve }))
    let connected = true
    commands.connectProvider.mockImplementationOnce(() => {
      connected = true
      return Promise.resolve({ status: 'ok', data: account })
    })
    commands.listProviderAccounts.mockImplementation(() => Promise.resolve({
      status: 'ok', data: { accounts: connected ? [account] : [], unavailable: [] },
    }))

    const disconnecting = store.disconnect(account.connectionId)
    connected = false
    expect(await store.connect(connectRequest)).toBe(true)
    resolveDisconnect({ status: 'ok', data: null })
    await disconnecting

    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(store.accounts).toEqual([account])
  })

  it('reconciles a disconnect that finishes after a newer connect', async () => {
    const store = useProvidersStore()
    store.accounts = [account]
    let resolveDisconnect!: (value: unknown) => void
    commands.disconnectProvider.mockImplementationOnce(() => new Promise(resolve => { resolveDisconnect = resolve }))
    commands.connectProvider.mockResolvedValueOnce({ status: 'ok', data: account })
    let connected = true
    commands.listProviderAccounts.mockImplementation(() => Promise.resolve({
      status: 'ok', data: { accounts: connected ? [account] : [], unavailable: [] },
    }))

    const disconnecting = store.disconnect(account.connectionId)
    expect(await store.connect(connectRequest)).toBe(true)
    connected = false
    resolveDisconnect({ status: 'ok', data: null })
    await disconnecting

    expect(store.accounts).toEqual([])
  })

  it.each(['error result', 'IPC rejection'] as const)('reports a failed disconnect after an intervening account load: %s', async failure => {
    const store = useProvidersStore()
    store.accounts = [account]
    let resolveDisconnect!: (value: unknown) => void
    let rejectDisconnect!: (reason: Error) => void
    commands.disconnectProvider.mockImplementationOnce(() => new Promise((resolve, reject) => {
      resolveDisconnect = resolve
      rejectDisconnect = reject
    }))
    const diagnostic = 'OS credential store could not remove the API credential'

    const disconnecting = store.disconnect(account.connectionId)
    await store.loadAccounts()
    if (failure === 'IPC rejection') rejectDisconnect(new Error(diagnostic))
    else resolveDisconnect({ status: 'error', error: { code: 'provider', message: diagnostic } })
    await disconnecting

    expect(store.accounts).toEqual([account])
    expect(store.error).toBe(diagnostic)
    expect(store.busy).toBe(false)
  })

  it('applies a successful disconnect after a later account load finishes first', async () => {
    const store = useProvidersStore()
    store.accounts = [account]
    let resolveDisconnect!: (value: unknown) => void
    commands.disconnectProvider.mockImplementationOnce(() => new Promise(resolve => { resolveDisconnect = resolve }))
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [account], unavailable: [] } })

    const disconnecting = store.disconnect(account.connectionId)
    await store.loadAccounts()
    expect(store.accounts).toEqual([account])
    resolveDisconnect({ status: 'ok', data: null })
    await disconnecting

    expect(store.accounts).toEqual([])
    expect(store.accountChangeRevision).toBe(1)
  })

  it('discards an account load that arrives after disconnect', async () => {
    const store = useProvidersStore()
    let resolveLoad!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(resolve => { resolveLoad = resolve }))
    commands.disconnectProvider.mockResolvedValueOnce({ status: 'ok', data: null })

    const loading = store.loadAccounts()
    await store.disconnect(account.connectionId)
    resolveLoad({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    await loading

    expect(store.accounts).toEqual([])
    expect(store.accountsLoading).toBe(false)
  })
})
