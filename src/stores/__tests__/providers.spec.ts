import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import * as providerMappingCache from '@/composables/providerRepositoryMappingCache'
import { IpcApiError } from '@/api/ipcResult'
import { PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_COPY } from '@/constants/providers'
import { MESSAGE_DEDUPE_WINDOW_MS } from '@/constants/messages'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import {
  CREDENTIAL_STORE_CAUSE_KEY_PREFIX, CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE,
  CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_SERVICE_MISSING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE,
  CREDENTIAL_STORE_UNKNOWN_CODE, CREDENTIAL_STORE_UNRECOGNISED_CODE,
} from '@/constants/credentialStore'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import type { IpcError, ProviderAccountView } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(), getProviderIssue: vi.fn(), connectProvider: vi.fn(), disconnectProvider: vi.fn(),
}))
const retryCredentialStoreMock = vi.hoisted(() => vi.fn(async (reload: () => void | Promise<void>) => { await reload() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/api/credentialStore', () => ({ retryCredentialStore: retryCredentialStoreMock }))

const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const connectRequest = { kind: 'gitHub', deployment: 'cloud', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com',
  token: 'fixture-token-not-a-live-secret', tokenKind: 'personalAccess', proxy: null, trustedRootPem: null } as const
const UNAVAILABLE_CODE = 'provider_unavailable'
const CHANGED_UNAVAILABLE_CODE = 'provider_access_denied'

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  retryCredentialStoreMock.mockImplementation(async reload => { await reload() })
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
})
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

describe('provider accounts', () => {
  it.each(['returned', 'rejected'] as const)('reports a terminal %s busy account load with a working retry action', async outcome => {
    vi.useFakeTimers()
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const error: IpcError = { code: 'scheduler_saturated', message: 'Account loading is busy' }
    if (outcome === 'returned') commands.listProviderAccounts.mockResolvedValue({ status: 'error', error })
    else commands.listProviderAccounts.mockRejectedValue(new IpcApiError(error))

    const loading = store.loadAccounts()
    await vi.advanceTimersByTimeAsync(0)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(0)
    for (let attempt = 2; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * TRANSIENT_READ_RETRY.multiplier ** (attempt - 2))
      expect(commands.listProviderAccounts).toHaveBeenCalledTimes(attempt)
      expect(messages.items).toHaveLength(attempt === TRANSIENT_READ_RETRY.attempts ? 1 : 0)
    }
    await loading
    expect(store.accountLoadCode).toBe(error.code)
    expect(store.error).toBe(PROVIDER_COPY.operationFailed)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    const [failure] = messages.items
    expect(failure?.key).toBe(PROVIDER_ACCOUNT_LOAD_TOAST_KEY)
    expect(failure?.failure?.code).toBe(error.code)
    expect(failure?.detail).toBe(error.message)
    expect(failure?.action?.label).toBe(PROVIDER_COPY.retryAccounts)
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.attempts)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)

    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    await messages.act(failure!.id)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(store.accounts).toEqual([account])
    expect(messages.items).toHaveLength(0)
  })
  it.each(['returned', 'rejected'] as const)('queues a direct %s credential approval without a message', async outcome => {
    const store = useProvidersStore()
    const error = { code: CREDENTIAL_STORE_PENDING_CODE, message: 'Waiting for keychain approval' } as const
    if (outcome === 'returned') commands.listProviderAccounts.mockResolvedValueOnce({ status: 'error', error })
    else commands.listProviderAccounts.mockRejectedValueOnce(new IpcApiError(error))
    await store.loadAccounts()
    expect(store.accountLoadCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval' }])
    expect(useMessagesStore().items).toHaveLength(0)
    await store.loadAccounts()
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(store.accounts).toEqual([account])
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it.each(['returned', 'rejected'] as const)('publishes a %s connect failure once', async outcome => {
    const diagnostic = 'Provider connection unavailable'
    if (outcome === 'returned') commands.connectProvider.mockResolvedValue({ status: 'error', error: { code: 'provider', message: diagnostic } })
    else commands.connectProvider.mockRejectedValue(new Error(diagnostic))
    expect(await useProvidersStore().connect(connectRequest)).toBe(false)
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['provider-account', 'connect',
      JSON.stringify([connectRequest.kind, connectRequest.apiOrigin, connectRequest.webOrigin])]))).toHaveLength(1)
  })
  it('dismisses a provider connect failure only for the successful endpoint', async () => {
    const other = { ...connectRequest, apiOrigin: 'https://other.example', webOrigin: 'https://other.example' }
    commands.connectProvider.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'first failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'second failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: account })
    const store = useProvidersStore()
    expect(await store.connect(connectRequest)).toBe(false)
    expect(await store.connect(other)).toBe(false)
    expect(await store.connect(connectRequest)).toBe(true)
    expect(useMessagesStore().items.map(item => item.key)).toEqual([JSON.stringify(['provider-account', 'connect',
      JSON.stringify([other.kind, other.apiOrigin, other.webOrigin])])])
  })
  it('reports a new pending credential after a resolved credential warning', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const unavailable = { connectionId: account.connectionId, detail: 'waiting for approval',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    await store.loadAccounts()
    expect(messages.items.filter(item => item.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE)).toHaveLength(0)
    expect(store.accountStates.map(state => state.kind)).toEqual(['credentialPending'])
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
    expect(toasts.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(0)

    await store.loadAccounts()
    expect(messages.items.filter(item => item.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(store.accountStates.map(state => state.kind)).toEqual(['available'])
    expect(toasts.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(0)

    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    await store.loadAccounts()
    expect(messages.items.filter(item => item.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
    expect(toasts.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(0)
  })

  it('keeps one account failure through code changes and pending until account success', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const key = `provider-account:${account.connectionId}`
    const unavailable = (errorCode: string) => ({ connectionId: account.connectionId, detail: errorCode,
      errorCode, credentialStoreReason: errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE ? 'promptPending' : undefined,
      canDisconnect: true })
    const loadUnavailable = async (errorCode: string) => {
      commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
        accounts: [], unavailable: [unavailable(errorCode)],
      } })
      await store.loadAccounts()
    }

    await loadUnavailable(CREDENTIAL_STORE_UNAVAILABLE_CODE)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
    expect(messages.items.filter(item => item.key === key)).toHaveLength(0)
    expect(toasts.items.filter(item => item.key === key)).toHaveLength(0)

    await loadUnavailable(UNAVAILABLE_CODE)
    expect(store.accountStates).toMatchObject([{ kind: 'unavailable', code: UNAVAILABLE_CODE }])
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(messages.items.filter(item => item.key === key)).toMatchObject([{ failure: { code: UNAVAILABLE_CODE } }])
    const unavailableMessageId = messages.items.find(item => item.key === key)?.id
    expect(unavailableMessageId).toBeDefined()
    expect(toasts.items.filter(item => item.key === key)).toMatchObject([{ message: PROVIDER_COPY.operationFailed }])
    const unavailableToastId = toasts.items.find(item => item.key === key)?.id
    expect(unavailableToastId).toBeDefined()

    await loadUnavailable(CHANGED_UNAVAILABLE_CODE)
    expect(store.accountStates).toMatchObject([{ kind: 'unavailable', code: CHANGED_UNAVAILABLE_CODE }])
    expect(messages.items.filter(item => item.key === key)).toMatchObject([{
      id: unavailableMessageId, count: 2, failure: { code: CHANGED_UNAVAILABLE_CODE },
    }])
    expect(toasts.items.filter(item => item.key === key)).toHaveLength(1)
    expect(toasts.items.find(item => item.key === key)?.id).not.toBe(unavailableToastId)

    await loadUnavailable(CREDENTIAL_STORE_UNAVAILABLE_CODE)
    expect(store.accountStates.map(state => state.kind)).toEqual(['credentialPending'])
    expect(messages.items.filter(item => item.key === key)).toHaveLength(1)
    expect(toasts.items.filter(item => item.key === key)).toHaveLength(1)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])

    await store.loadAccounts()
    expect(messages.items.filter(item => item.key === key)).toHaveLength(0)
    expect(toasts.items.filter(item => item.key === key)).toHaveLength(0)
  })

  it.each([CREDENTIAL_STORE_UNAVAILABLE_CODE, UNAVAILABLE_CODE])(
    'moves an available account to unavailable state with code %s', async errorCode => {
      const store = useProvidersStore()
      const messages = useMessagesStore()
      const toasts = useToastStore()
      const unavailable = { connectionId: account.connectionId, detail: 'account unavailable', errorCode,
        credentialStoreReason: errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE ? 'promptPending' : undefined,
        canDisconnect: true }
      await store.loadAccounts()
      commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })

      await store.loadAccounts()

      expect(store.accounts).toEqual([])
      expect(store.unavailable).toEqual([unavailable])
      expect(store.accountStates.map(state => state.kind)).toEqual([
        errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE ? 'credentialPending' : 'unavailable',
      ])
      if (errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
        expect(messages.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(0)
        expect(toasts.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(0)
        expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
      } else {
        expect(messages.items.filter(item => item.key === `provider-account:${account.connectionId}`))
          .toMatchObject([{ failure: { code: errorCode } }])
        expect(toasts.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(1)
        expect(useBackgroundTasksStore().queued).toHaveLength(0)
      }
    },
  )

  const causeKey = (kind: string) => `${CREDENTIAL_STORE_CAUSE_KEY_PREFIX}${kind}`
  const causeAccount = (index: number, reason: 'locked' | 'denied' | 'serviceMissing' | 'unrecognised') => ({
    connectionId: `github|account-${index}`, detail: `credential store unavailable: ${reason}`,
    errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: reason, canDisconnect: true })

  it.each([
    ['locked', 'credentialLocked', CREDENTIAL_STORE_LOCKED_CODE, CREDENTIAL_STORE_COPY.locked, PROVIDER_COPY.retryAccounts],
    ['denied', 'credentialDenied', CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_COPY.denied, PROVIDER_COPY.retryAccounts],
    ['serviceMissing', 'credentialServiceMissing', CREDENTIAL_STORE_SERVICE_MISSING_CODE,
      CREDENTIAL_STORE_COPY.serviceMissing, CREDENTIAL_STORE_COPY.reconnect],
    ['unrecognised', 'credentialUnrecognised', CREDENTIAL_STORE_UNRECOGNISED_CODE,
      CREDENTIAL_STORE_COPY.unrecognised, PROVIDER_COPY.retryAccounts],
  ] as const)('keeps %s credentials out of the pending state', async (reason, kind, code, copy, label) => {
    const store = useProvidersStore()
    const unavailable = causeAccount(1, reason)
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })

    await store.loadAccounts()

    expect(store.accountStates.map(state => state.kind)).toEqual([kind])
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items.filter(item => item.key === causeKey(kind)))
      .toMatchObject([{ failure: { code }, text: copy }])
    expect(useToastStore().items.filter(item => item.key === causeKey(kind))).toMatchObject([{ message: copy }])
    const failures = useMessagesStore().items.filter(item => item.key === causeKey(kind))
    expect(failures).toHaveLength(1)
    expect(failures[0]?.action?.label).toBe(label)
    await failures[0]?.action?.run()
    expect(retryCredentialStoreMock).toHaveBeenCalledTimes(1)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(store.accountStates.map(state => state.kind)).toEqual([kind])
    await store.loadAccounts()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('groups saved accounts without a Secret Service into one provider error', async () => {
    const store = useProvidersStore()
    const saved = [1, 2, 3, 4].map(index => causeAccount(index, 'serviceMissing'))
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: saved } })

    await store.loadAccounts()

    expect(store.unavailable.length).toBeGreaterThanOrEqual(2)
    expect(store.unavailable).toHaveLength(saved.length)
    const errors = useMessagesStore().items.filter(item => item.severity === 'error')
    expect(errors).toHaveLength(1)
    expect(errors[0]?.failure?.code).toBe(CREDENTIAL_STORE_SERVICE_MISSING_CODE)
    expect(errors[0]?.action?.label).toBe(CREDENTIAL_STORE_COPY.reconnect)
    for (const entry of saved) expect(errors[0]?.detail).toContain(entry.connectionId)
    expect(useToastStore().items.filter(item => item.kind === 'error')).toHaveLength(1)
  })

  it('keeps the same grouped error through reloads beyond the message dedupe window', async () => {
    vi.useFakeTimers()
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const saved = [1, 2, 3, 4].map(index => causeAccount(index, 'serviceMissing'))
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: saved } })

    await store.loadAccounts()
    expect(store.unavailable.length).toBeGreaterThanOrEqual(2)
    expect(store.unavailable).toHaveLength(saved.length)
    const [first] = messages.items
    expect(first?.failure?.code).toBe(CREDENTIAL_STORE_SERVICE_MISSING_CODE)
    expect(messages.items).toHaveLength(1)
    const firstToastId = useToastStore().items[0]?.id

    await vi.advanceTimersByTimeAsync(MESSAGE_DEDUPE_WINDOW_MS + 1)
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [...saved].reverse() } })
    await store.loadAccounts()
    await store.loadAccounts()

    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(3)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(first?.id)
    expect(messages.items[0]?.count).toBe(1)
    expect(useToastStore().items.filter(item => item.kind === 'error')).toHaveLength(1)
    expect(useToastStore().items[0]?.id).toBe(firstToastId)
  })

  it('replaces the group when membership changes and republishes after recovery', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const initial = [causeAccount(1, 'serviceMissing'), causeAccount(2, 'serviceMissing')]
    const added = causeAccount(3, 'serviceMissing')
    const expanded = [...initial, added]
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: initial } })
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: expanded } })
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [] } })
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: expanded } })

    await store.loadAccounts()
    expect(store.unavailable.length).toBeGreaterThanOrEqual(2)
    expect(messages.items).toHaveLength(1)
    const firstId = messages.items[0]?.id
    await store.loadAccounts()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).not.toBe(firstId)
    expect(messages.items[0]?.detail).toContain(added.connectionId)
    await store.loadAccounts()
    expect(messages.items).toHaveLength(0)
    await store.loadAccounts()
    expect(store.unavailable.length).toBeGreaterThanOrEqual(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.failure?.code).toBe(CREDENTIAL_STORE_SERVICE_MISSING_CODE)
  })

  it('keeps one error per distinct credential cause', async () => {
    const store = useProvidersStore()
    const saved = [causeAccount(1, 'locked'), causeAccount(2, 'locked'), causeAccount(3, 'denied'), causeAccount(4, 'denied')]
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: saved } })

    await store.loadAccounts()

    expect(store.unavailable).toHaveLength(saved.length)
    expect(useMessagesStore().items.map(item => item.failure?.code).sort())
      .toEqual([CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE])
  })

  it('moves the grouped credential error when the cause changes and clears it on recovery', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [causeAccount(1, 'locked'), causeAccount(2, 'locked')],
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [causeAccount(1, 'denied'), causeAccount(2, 'denied')],
    } }).mockResolvedValueOnce({ status: 'ok', data: { accounts: [account], unavailable: [] } })

    await store.loadAccounts()
    expect(messages.items.map(item => item.failure?.code)).toEqual([CREDENTIAL_STORE_LOCKED_CODE])
    await store.loadAccounts()
    expect(messages.items.map(item => item.failure?.code)).toEqual([CREDENTIAL_STORE_DENIED_CODE])
    await messages.items[0]?.action?.run()
    expect(retryCredentialStoreMock).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(0)
  })

  it('does not call an untyped credential failure pending', async () => {
    const store = useProvidersStore()
    const unavailable = { connectionId: account.connectionId, detail: 'credential store unavailable',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })

    await store.loadAccounts()

    expect(store.accountStates).toMatchObject([{ kind: 'unavailable', code: CREDENTIAL_STORE_UNAVAILABLE_CODE }])
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(useMessagesStore().items).toMatchObject([{ failure: { code: CREDENTIAL_STORE_UNKNOWN_CODE } }])
  })

  it.each(['available', 'absent'] as const)('retains an unavailable warning unless the account becomes available: %s', async destination => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const unavailable = { connectionId: account.connectionId, detail: 'account unavailable',
      errorCode: UNAVAILABLE_CODE, canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    await store.loadAccounts()
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: destination === 'available' ? [account] : [], unavailable: [],
    } })

    await store.loadAccounts()

    expect(store.accounts).toEqual(destination === 'available' ? [account] : [])
    expect(store.unavailable).toEqual([])
    expect(store.accountStates.map(state => state.kind)).toEqual(destination === 'available' ? ['available'] : [])
    expect(messages.items.some(item => item.key === `provider-account:${account.connectionId}`)).toBe(destination === 'absent')
    expect(toasts.items.some(item => item.key === `provider-account:${account.connectionId}`)).toBe(destination === 'absent')
  })

  it('keeps another account pending after one account reconnects', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const otherConnectionId = 'github|account-2'
    const pending = (connectionId: string) => ({ connectionId, detail: 'waiting for approval',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true })
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [pending(account.connectionId), pending(otherConnectionId)],
    } })
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [account], unavailable: [pending(otherConnectionId)],
    } })

    await store.loadAccounts()
    expect(messages.items.filter(item => item.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([account.connectionId, otherConnectionId])

    await store.loadAccounts()

    expect(messages.items.filter(item => item.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([otherConnectionId])
    expect(store.unavailable.map(item => item.connectionId)).toEqual([otherConnectionId])
  })

  it('reports a returning pending account while another account remains pending', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const otherConnectionId = 'github|account-2'
    const pending = (connectionId: string) => ({ connectionId, detail: 'waiting for approval',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true })
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [pending(account.connectionId), pending(otherConnectionId)],
    } })
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [pending(otherConnectionId)],
    } })
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [pending(account.connectionId), pending(otherConnectionId)],
    } })

    await store.loadAccounts()
    await store.loadAccounts()
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([otherConnectionId])
    expect(toasts.items.some(item => item.key === `provider-account:${account.connectionId}`)).toBe(false)
    await store.loadAccounts()

    expect(messages.items.filter(item => item.key === `provider-account:${account.connectionId}`)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([otherConnectionId, account.connectionId])
    expect(toasts.items.some(item => item.key === `provider-account:${account.connectionId}`)).toBe(false)
  })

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
    const messages = useMessagesStore()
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
    expect(messages.items).toMatchObject([{
      key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, severity: 'error', text: PROVIDER_COPY.operationFailed,
      count: 1,
    }])
    expect(messages.items[0]?.text).not.toContain('provider_profiles')
    expect(toasts.items).toHaveLength(0)
  })

  it('clears the prior account restoration failure after a successful retry', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    commands.listProviderAccounts.mockRejectedValueOnce(new Error('provider_profiles table read failed: disk detail'))

    await store.loadAccounts()
    expect(store.error).toBe(PROVIDER_COPY.operationFailed)
    expect(messages.items).toHaveLength(1)

    await store.loadAccounts()

    expect(store.error).toBeNull()
    expect(store.accounts).toEqual([account])
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('resolves a returned account-load error in the message centre after recovery', async () => {
    const store = useProvidersStore()
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Account load failed' } })
    await store.loadAccounts()
    expect(useMessagesStore().items).toMatchObject([{ text: PROVIDER_COPY.operationFailed }])
    expect(useMessagesStore().items).toHaveLength(1)

    await store.loadAccounts()
    expect(store.accounts).toEqual([account])
    expect(useMessagesStore().items).toHaveLength(0)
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
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['provider-account', 'disconnect', account.connectionId]))).toHaveLength(1)
  })

  it('keeps usable saved accounts visible alongside credential restoration failures', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const unavailable = { connectionId: 'gitlab|https://gitlab.com:443/api/v4|2', detail: 'waiting for approval',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [unavailable] } })
    await store.loadAccounts()
    expect(store.accounts).toHaveLength(1)
    expect(store.unavailable).toEqual([unavailable])
    expect(messages.items.some(item => item.key === `provider-account:${unavailable.connectionId}`)).toBe(false)
    expect(toasts.items.some(item => item.key === `provider-account:${unavailable.connectionId}`)).toBe(false)
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([unavailable.connectionId])
    commands.disconnectProvider.mockResolvedValue({ status: 'ok', data: null })
    await store.disconnect(unavailable.connectionId)
    expect(commands.disconnectProvider).toHaveBeenCalledWith(unavailable.connectionId)
    expect(store.accounts).toHaveLength(1)
    expect(store.unavailable).toHaveLength(0)
    expect(messages.items.some(item => item.key === `provider-account:${unavailable.connectionId}`)).toBe(false)
    expect(toasts.items.some(item => item.key === `provider-account:${unavailable.connectionId}`)).toBe(false)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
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

  it('clears only the recovered account warning after connecting', async () => {
    const store = useProvidersStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const otherConnectionId = 'github|account-2'
    const pending = (connectionId: string) => ({ connectionId, detail: 'waiting for approval',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true })
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [], unavailable: [pending(account.connectionId), pending(otherConnectionId)],
    } })
    commands.connectProvider.mockResolvedValueOnce({ status: 'ok', data: account })

    await store.loadAccounts()
    expect(messages.items.filter(item => item.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([account.connectionId, otherConnectionId])
    expect(await store.connect(connectRequest)).toBe(true)

    expect(store.unavailable.map(item => item.connectionId)).toEqual([otherConnectionId])
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.map(task => task.identityKey)).toEqual([otherConnectionId])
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
