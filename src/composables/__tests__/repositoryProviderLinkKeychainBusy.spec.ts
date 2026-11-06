import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryProviderAccount } from '@/composables/repositoryProviderLink'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { CREDENTIAL_STORE_BUSY_CODE, CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { PR_INBOX_EMPTY_STATES } from '@/constants/pullRequestInbox'
import { REPOSITORY_PROVIDER_LEASE_RETRY_MS } from '@/constants/savedPrViews'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type {
  ForwardRepositoryLinkOutcome, IpcError, LinkedProviderRepository, ProviderAccountUnavailable,
  ProviderAccountView, Result,
} from '@/types/generated/bindings'

const bindings = vi.hoisted(() => ({
  resolveRepositoryProviderLink: vi.fn(),
  listProviderAccounts: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: bindings }))

const REPO_PATH = '/home/dev/next-git-gui'
const APPROVAL_INSTRUCTION = CREDENTIAL_STORE_COPY.detail
const linked: LinkedProviderRepository = { providerAccountId: 'provider_account:1', host: 'github.com', fullPath: 'exploshot/next-git-gui' }
const account: ProviderAccountView = {
  connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: 'account-1',
  login: 'exploshot', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: linked.providerAccountId,
}
const slowAccount: ProviderAccountUnavailable = {
  connectionId: 'github|slow', detail: 'keychain is slow', errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE,
  credentialStoreReason: 'slow', canDisconnect: true,
}
const scopes: ReturnType<typeof effectScope>[] = []

function ok<T>(data: T): Result<T, IpcError> { return { status: 'ok', data } }
function resolved(): Result<ForwardRepositoryLinkOutcome, IpcError> {
  return ok({ resolution: { kind: 'resolved', repository: linked }, unrecognizedRemotes: [], unconnectedHosts: [] })
}

function setup() {
  const repoPath = ref<string | null>(REPO_PATH)
  const scope = effectScope()
  scopes.push(scope)
  const composed = scope.run(() => useRepositoryProviderAccount(() => repoPath.value))
  if (composed === undefined) throw new Error('Expected the provider account composable')
  return composed
}

function queuedSubjects(): (string | null)[] {
  return useBackgroundTasksStore().queued.map(task => task.subject)
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  resetProviderAccountsBootstrap()
  vi.useFakeTimers()
  bindings.listProviderAccounts.mockResolvedValue(ok({ accounts: [account], unavailable: [] }))
})

afterEach(() => {
  for (const scope of scopes.splice(0)) scope.stop()
  vi.useRealTimers()
})

describe('a slow keychain read', () => {
  it('shows the busy copy, never the approval instruction, and retries on its own', async () => {
    bindings.resolveRepositoryProviderLink
      .mockResolvedValueOnce({ status: 'error', error: { code: CREDENTIAL_STORE_BUSY_CODE, message: 'slow' } })
      .mockResolvedValue(resolved())
    const { accountId, failure } = setup()
    await flushPromises()
    expect(queuedSubjects()).toEqual([CREDENTIAL_STORE_COPY.busy])
    expect(queuedSubjects()).not.toContain(CREDENTIAL_STORE_COPY.unavailable)
    expect(CREDENTIAL_STORE_COPY.busy).not.toContain(APPROVAL_INSTRUCTION)
    expect(useBackgroundTasksStore().queued.some(task => task.kind === 'credential-approval')).toBe(false)
    expect(failure.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(REPOSITORY_PROVIDER_LEASE_RETRY_MS)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(2)
    expect(accountId.value).toBe(linked.providerAccountId)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
  })

  it('treats a slow account as busy, not as a pending approval', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(resolved())
    bindings.listProviderAccounts
      .mockResolvedValueOnce(ok({ accounts: [], unavailable: [slowAccount] }))
      .mockResolvedValue(ok({ accounts: [account], unavailable: [] }))
    const { accountId } = setup()
    await flushPromises()
    expect(queuedSubjects()).toEqual([CREDENTIAL_STORE_COPY.busy])
    expect(useBackgroundTasksStore().queued.some(task => task.kind === 'credential-approval')).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(REPOSITORY_PROVIDER_LEASE_RETRY_MS)
    expect(accountId.value).toBe(linked.providerAccountId)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
  })

  it('keeps the busy inbox state free of the approval instruction', () => {
    const states = Object.values(PR_INBOX_EMPTY_STATES)
    expect(states.length).toBeGreaterThanOrEqual(3)
    const busy = PR_INBOX_EMPTY_STATES.credentialBusy
    expect(busy.line).toBe(CREDENTIAL_STORE_COPY.busy)
    expect(`${busy.line} ${busy.detail}`).not.toContain(APPROVAL_INSTRUCTION)
    expect(PR_INBOX_EMPTY_STATES.credentialPending.detail).toContain(APPROVAL_INSTRUCTION)
  })
})
