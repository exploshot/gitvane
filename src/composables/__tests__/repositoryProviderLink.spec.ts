import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { resolveRepositoryProviderLink, useRepositoryProviderAccount } from '@/composables/repositoryProviderLink'
import { bootstrapProviderAccounts, resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { REPOSITORY_PROVIDER_LEASE_BUSY_CODE, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT, REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER, SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type {
  ForwardRepositoryLinkOutcome, IpcError, LinkedProviderRepository, ProviderAccountView, Result,
} from '@/types/generated/bindings'

const bindings = vi.hoisted(() => ({
  resolveRepositoryProviderLink: vi.fn(),
  listProviderAccounts: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: bindings }))

const REPO_PATH = '/home/dev/next-git-gui'
const OTHER_REPO_PATH = '/other'
const linked: LinkedProviderRepository = { providerAccountId: 'provider_account:1', host: 'github.com', fullPath: 'exploshot/next-git-gui' }
const account: ProviderAccountView = {
  connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: 'account-1',
  login: 'exploshot', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: linked.providerAccountId,
}
const scopes: ReturnType<typeof effectScope>[] = []

function ok<T>(data: T): Result<T, IpcError> { return { status: 'ok', data } }
function outcome(resolution: ForwardRepositoryLinkOutcome['resolution']): ForwardRepositoryLinkOutcome {
  return { resolution, unrecognizedRemotes: [], unconnectedHosts: [] }
}

function setup(initial: string | null = REPO_PATH) {
  const repoPath = ref<string | null>(initial)
  const scope = effectScope()
  scopes.push(scope)
  const resolved = scope.run(() => useRepositoryProviderAccount(() => repoPath.value))
  if (resolved === undefined) throw new Error('Expected the provider account composable')
  return { repoPath, ...resolved }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  resetProviderAccountsBootstrap()
  bindings.listProviderAccounts.mockResolvedValue(ok({ accounts: [account], unavailable: [] }))
})

afterEach(() => {
  for (const scope of scopes.splice(0)) scope.stop()
  vi.useRealTimers()
})

describe('useRepositoryProviderAccount', () => {
  it('waits for the picker-granted repository load before resolving its provider', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: REPO_PATH, loadState: 'loading' })
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'noRemote' })))
    const { accountId, failure } = setup()
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).not.toHaveBeenCalled()

    repository.$patch({ loadState: 'ready', loadGeneration: 1 })
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(1)
    expect(accountId.value).toBeNull()
    expect(failure.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('clears an earlier grant refusal after a picker-granted load', async () => {
    bindings.resolveRepositoryProviderLink
      .mockResolvedValueOnce({ status: 'error', error: { code: 'repository_not_in_session', message: 'Grant denied' } })
      .mockResolvedValueOnce(ok(outcome({ kind: 'noRemote' })))
    setup()
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(1)

    useRepositoryStore().$patch({ repoPath: REPO_PATH, loadState: 'ready', loadGeneration: 1 })
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it.each(['repository_not_in_session', 'provider'])('publishes provider-link failures by typed code: %s', async code => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: { code, message: 'Link failed' } })
    setup()
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe(code)
  })

  it.each(['repository_not_in_session', 'provider'])('preserves thrown provider-link codes: %s', async code => {
    bindings.resolveRepositoryProviderLink.mockRejectedValue({ code, message: 'Link failed' })
    setup()
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe(code)
  })
  it.each([IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE, CREDENTIAL_STORE_PENDING_CODE])(
    'keeps nonfailure provider-link outcomes out of Messages: %s', async code => {
      bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: { code, message: 'Lookup did not complete' } })
      const { accountId, failure } = setup()
      await flushPromises()
      expect(accountId.value).toBeNull()
      expect(failure.value).toBeNull()
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useToastStore().items).toHaveLength(0)
    })
  it('updates one repository-link failure across codes and dismisses it only after success', async () => {
    bindings.resolveRepositoryProviderLink
      .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Provider refused link' } })
      .mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Link transport failed' } })
      .mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
      .mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
    const { repoPath, failure } = setup()
    await flushPromises()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const firstId = messages.items[0]!.id
    expect(useToastStore().items).toHaveLength(0)
    repoPath.value = OTHER_REPO_PATH
    await flushPromises()
    expect(messages.items.map(item => item.id)).toEqual([firstId])
    repoPath.value = REPO_PATH
    await flushPromises()
    expect(messages.items).toMatchObject([{ id: firstId, count: 2, text: 'Link transport failed',
      failure: { code: 'transport' } }])
    expect(useToastStore().items).toHaveLength(0)
    expect(failure.value).toBe('Link transport failed')
    repoPath.value = OTHER_REPO_PATH
    await flushPromises()
    repoPath.value = REPO_PATH
    await flushPromises()
    expect(failure.value).toBeNull()
    expect(messages.items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(5)
  })
  it('waits for a contended worktree and resolves the account without a failure message', async () => {
    vi.useFakeTimers()
    bindings.resolveRepositoryProviderLink
      .mockResolvedValueOnce({ status: 'error', error: { code: REPOSITORY_PROVIDER_LEASE_BUSY_CODE,
        message: 'worktree occupied by agent runtime' } })
      .mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const { accountId, failure } = setup()
    await flushPromises()
    expect(accountId.value).toBeNull()
    expect(failure.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: REPO_PATH,
      subject: SAVED_PR_VIEW_COPY.accountPending }])
    await vi.advanceTimersByTimeAsync(REPOSITORY_PROVIDER_LEASE_RETRY_MS)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(2)
    expect(accountId.value).toBe(linked.providerAccountId)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it.each(['link', 'account'] as const)('resolves a %s keychain approval without repository input changes', async source => {
    vi.useFakeTimers()
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    if (source === 'link') {
      bindings.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'error', error: {
        code: CREDENTIAL_STORE_PENDING_CODE, message: 'Awaiting approval',
      } })
    } else {
      bindings.listProviderAccounts.mockResolvedValueOnce({ status: 'error', error: {
        code: CREDENTIAL_STORE_PENDING_CODE, message: 'Awaiting approval',
      } })
    }
    const { accountId, failure } = setup()
    await flushPromises()
    expect(accountId.value).toBeNull()
    expect(failure.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.some(task => task.repoPath === REPO_PATH
      && task.subject === CREDENTIAL_STORE_COPY.unavailable)).toBe(true)

    await vi.advanceTimersByTimeAsync(REPOSITORY_PROVIDER_LEASE_RETRY_MS)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(2)
    expect(accountId.value).toBe(linked.providerAccountId)
    expect(failure.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued.filter(task => task.repoPath === REPO_PATH)).toHaveLength(0)
    if (source === 'account') expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(2)
  })
  it('keeps repeated lease contention queued until the account resolves', async () => {
    vi.useFakeTimers()
    const refusal = 'worktree occupied by agent reviewer on task NGG-1964'
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: {
      code: REPOSITORY_PROVIDER_LEASE_BUSY_CODE, message: refusal,
    } })
    const { accountId, failure } = setup()
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(1)
    const busyReads = REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT + 2
    for (let attempt = 0; attempt < busyReads - 1; attempt += 1) {
      const delay = Math.min(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
        REPOSITORY_PROVIDER_LEASE_RETRY_MS * REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER ** Math.min(attempt, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT))
      await vi.advanceTimersByTimeAsync(delay)
    }
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(busyReads)
    expect(accountId.value).toBeNull()
    expect(failure.value).toBeNull()
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: REPO_PATH,
      subject: SAVED_PR_VIEW_COPY.accountPending }])
    expect(useMessagesStore().items).toHaveLength(0)
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    await vi.advanceTimersByTimeAsync(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(busyReads + 1)
    expect(accountId.value).toBe(linked.providerAccountId)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('resolves the account from the repository link without the pull request dashboard', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const { accountId, failure } = setup()
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledWith(REPO_PATH)
    expect(accountId.value).toBe(linked.providerAccountId)
    expect(failure.value).toBeNull()
  })

  it('keeps the initiating account store while the link lookup is pending', async () => {
    let finish!: (value: Result<ForwardRepositoryLinkOutcome, IpcError>) => void
    bindings.resolveRepositoryProviderLink.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const firstPinia = createPinia()
    setActivePinia(firstPinia)
    const first = setup()
    const secondPinia = createPinia()
    setActivePinia(secondPinia)
    useProvidersStore(secondPinia).$patch({ accountsLoaded: true })

    finish(ok(outcome({ kind: 'resolved', repository: linked })))
    await flushPromises()

    expect(first.accountId.value).toBe(linked.providerAccountId)
    expect(useProvidersStore(firstPinia).accounts).toEqual([account])
    expect(useProvidersStore(secondPinia).accounts).toEqual([])
  })

  it('restores accounts once across repeated checkout switches', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const first = setup()
    await flushPromises()
    const second = setup(OTHER_REPO_PATH)
    await flushPromises()
    second.repoPath.value = REPO_PATH
    await flushPromises()
    expect(first.accountId.value).toBe(linked.providerAccountId)
    expect(second.accountId.value).toBe(linked.providerAccountId)
    expect(second.failure.value).toBeNull()
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
  })

  it('reuses a successful account load within the same checkout', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const first = setup()
    await flushPromises()
    const second = setup(REPO_PATH)
    await flushPromises()
    expect(first.accountId.value).toBe(linked.providerAccountId)
    expect(second.accountId.value).toBe(linked.providerAccountId)
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
  })

  it('keeps session accounts after visiting a checkout without a provider link', async () => {
    bindings.resolveRepositoryProviderLink
      .mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
      .mockResolvedValueOnce(ok(outcome({ kind: 'noRemote' })))
      .mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
    const { repoPath, accountId } = setup()
    await flushPromises()
    expect(accountId.value).toBe(linked.providerAccountId)

    repoPath.value = OTHER_REPO_PATH
    await flushPromises()
    repoPath.value = REPO_PATH
    await flushPromises()

    expect(accountId.value).toBe(linked.providerAccountId)
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
  })

  it('reports a restore failure after an explicit account refresh instead of using stale accounts', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const first = setup()
    await flushPromises()
    bindings.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'credential unavailable' } })
    await bootstrapProviderAccounts(true)
    const second = setup(OTHER_REPO_PATH)
    await flushPromises()

    expect(first.accountId.value).toBe(linked.providerAccountId)
    expect(second.accountId.value).toBeNull()
    expect(second.failure.value).toBe('credential unavailable')
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(2)
  })

  it('leaves the account empty when the linked account is not connected', async () => {
    bindings.listProviderAccounts.mockResolvedValue(ok({ accounts: [], unavailable: [] }))
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const { accountId, failure } = setup()
    await flushPromises()
    expect(accountId.value).toBeNull()
    expect(failure.value).toBeNull()
  })

  it('reports account restoration failure instead of an unconnected account', async () => {
    bindings.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'account store unavailable' } })
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const { accountId, failure } = setup()
    await flushPromises()
    expect(accountId.value).toBeNull()
    expect(failure.value).toBe('account store unavailable')
  })

  it('keeps a failed restoration to one attempt across checkout switches', async () => {
    bindings.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'account store unavailable' } })
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    const first = setup()
    await flushPromises()
    const second = setup(OTHER_REPO_PATH)
    await flushPromises()

    expect(first.failure.value).toBe('account store unavailable')
    expect(second.failure.value).toBe('account store unavailable')
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
  })

  it('reports typed unavailable while keeping account lookup idle for a lost session', async () => {
    bindings.resolveRepositoryProviderLink
      .mockResolvedValueOnce(ok(outcome({ kind: 'unavailable' })))
      .mockRejectedValueOnce(new Error('second lookup should not run'))
    const { accountId, failure } = setup('remote://session/grant')
    await flushPromises()
    expect(accountId.value).toBeNull()
    expect(failure.value).toBe(REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(1)
    expect(bindings.listProviderAccounts).not.toHaveBeenCalled()
  })

  it('treats a superseded provider identity as unavailable without loading an account', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'superseded', fullPath: linked.fullPath, replacementRemoteId: '43' })))
    const result = await resolveRepositoryProviderLink(REPO_PATH)
    expect(result).toEqual({ kind: 'notLinked', reason: 'unavailable' })
    expect(bindings.listProviderAccounts).not.toHaveBeenCalled()
  })

  it('reports a failed resolution instead of claiming no account exists', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'link lookup failed' } })
    const { accountId, failure } = setup()
    await flushPromises()
    expect(accountId.value).toBeNull()
    expect(failure.value).toBe('link lookup failed')
    bindings.resolveRepositoryProviderLink.mockRejectedValue(new Error('ipc closed'))
    const rejected = setup(OTHER_REPO_PATH)
    await flushPromises()
    expect(rejected.failure.value).not.toBeNull()
    expect(rejected.failure.value).not.toBe(SAVED_PR_VIEW_COPY.noAccount)
  })

  it('drops a stale resolution after the repository changes and clears on close', async () => {
    let resolveFirst!: (value: Result<ForwardRepositoryLinkOutcome, IpcError>) => void
    bindings.resolveRepositoryProviderLink
      .mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve }))
      .mockResolvedValueOnce(ok(outcome({ kind: 'noRemote' })))
    const { repoPath, accountId } = setup()
    repoPath.value = OTHER_REPO_PATH
    await flushPromises()
    resolveFirst(ok(outcome({ kind: 'resolved', repository: linked })))
    await flushPromises()
    expect(accountId.value).toBeNull()
    repoPath.value = null
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(2)
    expect(accountId.value).toBeNull()
  })
})
