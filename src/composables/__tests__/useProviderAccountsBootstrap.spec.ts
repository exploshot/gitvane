import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'

import {
  bootstrapProviderAccounts,
  resetProviderAccountsBootstrap,
  useProviderAccountsBootstrap,
} from '@/composables/useProviderAccountsBootstrap'
import { PROVIDER_COPY } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderAccountView } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ listProviderAccounts: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const STORED_ACCOUNTS: ProviderAccountView[] = [
  { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'marc',
    apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' },
]
const EXPECTED_BACKEND_CALLS_FOR_OVERLAPPING_LOADS = 1

function mountBootstrap(pinia: ReturnType<typeof createPinia>) {
  return mount(defineComponent({ setup() { useProviderAccountsBootstrap(); return () => null } }), { global: { plugins: [pinia] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  resetProviderAccountsBootstrap()
})

describe('useProviderAccountsBootstrap', () => {
  it('populates the store from a mount before any view would have asked for accounts', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: STORED_ACCOUNTS, unavailable: [] } })
    const pinia = createPinia()
    const providers = useProvidersStore(pinia)
    expect(providers.accounts).toHaveLength(0)

    mountBootstrap(pinia)
    await flushPromises()

    expect(providers.accounts).toHaveLength(STORED_ACCOUNTS.length)
    expect(providers.accountsLoading).toBe(false)
  })

  it('issues exactly one backend call for two overlapping loads', async () => {
    let resolve!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(res => { resolve = res }))
    const pinia = createPinia()
    useProvidersStore(pinia)

    mountBootstrap(pinia)
    mountBootstrap(pinia)
    await flushPromises()
    resolve({ status: 'ok', data: { accounts: STORED_ACCOUNTS, unavailable: [] } })
    await flushPromises()

    const actual = commands.listProviderAccounts.mock.calls.length
    expect(actual).toBe(EXPECTED_BACKEND_CALLS_FOR_OVERLAPPING_LOADS)
  })

  it('returns the same in-flight promise to a second overlapping caller', () => {
    let resolve!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(res => { resolve = res }))
    const pinia = createPinia()
    useProvidersStore(pinia)

    const first = bootstrapProviderAccounts()
    const second = bootstrapProviderAccounts()

    expect(second).toBe(first)
    resolve({ status: 'ok', data: { accounts: [], unavailable: [] } })
  })

  it('reruns restoration once when an account change arrives during the initial load', async () => {
    let resolve!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(res => { resolve = res }))
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: STORED_ACCOUNTS, unavailable: [] } })
    const pinia = createPinia()
    const providers = useProvidersStore(pinia)

    const first = bootstrapProviderAccounts()
    const changed = bootstrapProviderAccounts(true)
    const overlapping = bootstrapProviderAccounts(true)
    expect(changed).toBe(overlapping)
    resolve({ status: 'ok', data: { accounts: [], unavailable: [] } })
    await Promise.all([first, changed])

    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(STORED_ACCOUNTS.length).toBeGreaterThan(0)
    expect(providers.accounts).toHaveLength(STORED_ACCOUNTS.length)
  })

  it('queues a later account change while the first refresh is running', async () => {
    let resolveInitial!: (value: unknown) => void
    let resolveRefresh!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(res => { resolveInitial = res }))
      .mockImplementationOnce(() => new Promise(res => { resolveRefresh = res }))
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: STORED_ACCOUNTS, unavailable: [] } })
    const pinia = createPinia()
    const providers = useProvidersStore(pinia)

    const initial = bootstrapProviderAccounts()
    const firstChange = bootstrapProviderAccounts(true)
    resolveInitial({ status: 'ok', data: { accounts: [], unavailable: [] } })
    await vi.waitFor(() => expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2))
    const laterChange = bootstrapProviderAccounts(true)
    resolveRefresh({ status: 'ok', data: { accounts: [], unavailable: [] } })
    await Promise.all([initial, firstChange, laterChange])

    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(3)
    expect(STORED_ACCOUNTS.length).toBeGreaterThan(0)
    expect(providers.accounts).toHaveLength(STORED_ACCOUNTS.length)
  })

  it('leaves the store renderable and does not throw out of the shell when the load rejects', async () => {
    commands.listProviderAccounts.mockRejectedValue(new Error('bridge closed'))
    const pinia = createPinia()
    const providers = useProvidersStore(pinia)

    expect(() => mountBootstrap(pinia)).not.toThrow()
    const pending = bootstrapProviderAccounts()
    await expect(pending).resolves.toBeUndefined()
    await flushPromises()

    expect(providers.accounts).toEqual([])
    expect(providers.accountsLoading).toBe(false)
    expect(providers.error).toBe(PROVIDER_COPY.operationFailed)
  })

  it('retries account loading after an explicit refresh following a rejected request', async () => {
    commands.listProviderAccounts
      .mockRejectedValueOnce(new Error('bridge closed'))
      .mockResolvedValueOnce({ status: 'ok', data: { accounts: STORED_ACCOUNTS, unavailable: [] } })
    const pinia = createPinia()
    const providers = useProvidersStore(pinia)

    expect(STORED_ACCOUNTS.length).toBeGreaterThan(0)
    await bootstrapProviderAccounts()
    await bootstrapProviderAccounts(true)

    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(providers.accounts).toHaveLength(STORED_ACCOUNTS.length)
  })
})
