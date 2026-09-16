import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useProvidersStore } from '@/stores/providers'
import type { ProviderAccountView, ProviderSignInStatus } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  beginProviderSignIn: vi.fn(), pollProviderSignIn: vi.fn(), cancelProviderSignIn: vi.fn(),
  listProviderRepositories: vi.fn(), connectProvider: vi.fn(), getProviderOauthAvailability: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const account: ProviderAccountView = {
  connectionId: 'github|https://api.github.com:443|1', kind: 'gitHub', deployment: 'cloud',
  accountId: '1', login: 'fixture-user', apiOrigin: 'https://api.github.com:443',
  webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1',
}
function status(state: ProviderSignInStatus['state'], attemptId = 'attempt-a'): ProviderSignInStatus {
  return { attemptId, kind: 'gitHub', state, verificationUrl: 'https://github.com/login/device',
    userCode: 'ABCD-EFGH', expiresInSeconds: 300, pollIntervalSeconds: 1,
    account: state === 'connected' ? account : null, failure: null }
}
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  vi.useFakeTimers()
  commands.listProviderRepositories.mockResolvedValue({ status: 'ok', data: { items: [], nextCursor: null } })
})
afterEach(() => { vi.useRealTimers() })

describe('browser sign-in lifecycle', () => {
  it('adopts an immediately connected response without waiting for a poll', async () => {
    commands.beginProviderSignIn.mockResolvedValue({ status: 'ok', data: status('connected') })
    const store = useProvidersStore()
    await store.startSignIn('gitHub', 'full')
    expect(store.accounts).toEqual([account])
    expect(store.accountId).toBe(account.connectionId)
    expect(store.signingIn).toBe(false)
    expect(commands.pollProviderSignIn).not.toHaveBeenCalled()
    expect(commands.connectProvider).not.toHaveBeenCalled()
  })

  it('serializes begin requests and cancels a late attempt after the form closes', async () => {
    const pending = deferred<{ status: 'ok'; data: ProviderSignInStatus }>()
    commands.beginProviderSignIn.mockReturnValue(pending.promise)
    commands.cancelProviderSignIn.mockResolvedValue({ status: 'ok', data: status('cancelled') })
    const store = useProvidersStore()
    const starting = store.startSignIn('gitHub', 'full')
    await store.startSignIn('gitLab', 'readOnly')
    await store.cancelSignIn()
    await store.startSignIn('gitLab', 'full')
    expect(commands.beginProviderSignIn).toHaveBeenCalledTimes(1)
    pending.resolve({ status: 'ok', data: status('waiting') })
    await starting
    expect(commands.cancelProviderSignIn).toHaveBeenCalledWith('attempt-a')
    expect(store.signIn?.state).toBe('cancelled')
    expect(store.signingIn).toBe(false)
    expect(store.accounts).toHaveLength(0)
  })

  it('shows a completed publication when cancellation arrives too late', async () => {
    const store = useProvidersStore()
    store.signIn = status('exchanging')
    commands.cancelProviderSignIn.mockResolvedValue({ status: 'ok', data: status('connected') })
    await store.cancelSignIn()
    expect(store.signIn?.state).toBe('connected')
    expect(store.accounts).toEqual([account])
    expect(store.accountId).toBe(account.connectionId)
  })

  it('keeps an attempt available for cancellation when status polling rejects', async () => {
    commands.beginProviderSignIn.mockResolvedValue({ status: 'ok', data: status('waiting') })
    commands.pollProviderSignIn.mockRejectedValue(new Error('IPC unavailable'))
    const store = useProvidersStore()
    const starting = store.startSignIn('gitHub', 'full')
    await vi.advanceTimersByTimeAsync(1000)
    await starting
    expect(store.error).toBe('IPC unavailable')
    expect(store.signIn?.attemptId).toBe('attempt-a')
    expect(store.signingIn).toBe(true)
    commands.cancelProviderSignIn.mockResolvedValue({ status: 'ok', data: status('cancelled') })
    await store.cancelSignIn()
    expect(store.signingIn).toBe(false)
  })

  it('retains cancellation failure instead of claiming the account was cancelled', async () => {
    const store = useProvidersStore()
    store.signIn = status('exchanging')
    commands.cancelProviderSignIn.mockRejectedValue(new Error('IPC disconnected'))
    await store.cancelSignIn()
    expect(store.signIn?.state).toBe('exchanging')
    expect(store.error).toBe('IPC disconnected')
    expect(store.signInCancelling).toBe(false)
  })

  it('ignores a stale poll after cancellation and refuses a mismatched attempt', async () => {
    const pending = deferred<{ status: 'ok'; data: ProviderSignInStatus }>()
    commands.beginProviderSignIn.mockResolvedValue({ status: 'ok', data: status('waiting') })
    commands.pollProviderSignIn.mockReturnValue(pending.promise)
    const store = useProvidersStore()
    const starting = store.startSignIn('gitHub', 'full')
    await vi.advanceTimersByTimeAsync(1000)
    commands.cancelProviderSignIn.mockResolvedValue({ status: 'ok', data: status('cancelled') })
    await store.cancelSignIn()
    pending.resolve({ status: 'ok', data: status('connected') })
    await starting
    expect(store.signIn?.state).toBe('cancelled')
    expect(store.accounts).toHaveLength(0)
    store.signIn = status('waiting')
    commands.cancelProviderSignIn.mockResolvedValue({ status: 'ok', data: status('connected', 'foreign-attempt') })
    await store.cancelSignIn()
    expect(store.signIn?.attemptId).toBe('attempt-a')
    expect(store.accounts).toHaveLength(0)
    expect(store.error).toContain('another attempt')
  })
})
