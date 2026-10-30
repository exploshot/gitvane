import { flushPromises } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useIssueIntakeRequestsStore } from '@/stores/issueIntakeRequests'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { CREDENTIAL_CAUSE_KINDS, CREDENTIAL_CAUSES } from '@/utils/credentialCauses'
import { CREDENTIAL_STORE_SERVICE_MISSING_CODE, CREDENTIAL_STORE_UNRECOGNISED_CODE } from '@/constants/credentialStore'
import { ISSUE_FILTER_IDS, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import type { ProviderRepository } from '@/types/generated/bindings'

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listProviderIssues: vi.fn() }))
const namedCauses = CREDENTIAL_CAUSE_KINDS.map(kind => CREDENTIAL_CAUSES[kind])
  .filter(cause => cause.code === CREDENTIAL_STORE_SERVICE_MISSING_CODE || cause.code === CREDENTIAL_STORE_UNRECOGNISED_CODE)

vi.mock('@tauri-apps/api/core', async importOriginal => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(), invoke: ipc.invoke,
}))
vi.mock('@/api/ipcCommands', () => ({ commands: { listProviderIssues: ipc.listProviderIssues } }))

beforeEach(() => {
  vi.resetAllMocks()
  ipc.invoke.mockResolvedValue(undefined)
})

function createIntake() {
  setActivePinia(createPinia())
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  const loadError = ref<string | null>(null)
  const repository = { fullPath: 'owner/repo' } as ProviderRepository
  const context = { props: { repoPath: '/repo' }, state: ref({ kind: 'ready' }), source: ref(ISSUE_SOURCE_IDS.all),
    trackerListReady: ref(false), trackerBindings: ref([]), trackerLoading: ref(false), trackerError: ref(null),
    filter: ref(ISSUE_FILTER_IDS.open), issueState: ref(ISSUE_STATE_IDS.open),
    mentionsReady: ref(false), providerListReady: ref(false), issueLookupRequest: ref(0),
    generation: ref(0), providerRequest: ref(0), loading: ref(false), cursor: ref<string | null>(null),
    nextCursor: ref<string | null>(null), nextSyncAt: ref(0), lastSyncedAt: ref<number | null>(null),
    issues: ref([]), history: ref([]), scheduleSync: vi.fn(), getRepository: () => repository,
    loadError, background: tasks, messages } as unknown as Parameters<ReturnType<typeof useIssueIntakeRequestsStore>['create']>[0]
  return { intake: useIssueIntakeRequestsStore().create(context), tasks, messages, loadError }
}

describe('useIssueIntakeRequests', () => {
  it('publishes automatic and manual failures once from the owning store', () => {
    const loadError = ref<string | null>(null)
    setActivePinia(createPinia())
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const context = { props: { repoPath: '/repo' }, state: ref({ kind: 'ready' }), source: ref(ISSUE_SOURCE_IDS.all),
      trackerListReady: ref(false), trackerBindings: ref([]), trackerLoading: ref(false), trackerError: ref(null),
      loadError, background: tasks, messages } as unknown as Parameters<ReturnType<typeof useIssueIntakeRequestsStore>['create']>[0]
    const intake = useIssueIntakeRequestsStore().create(context)
    intake.failure('/repo', true, { code: 'ipc', message: 'offline' })
    expect(loadError.value).not.toBeNull()
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(REPOSITORY_ISSUES_COPY.loadFailed)
    messages.clear()
    intake.failure('/repo', false, { code: 'ipc', message: 'offline' })
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(REPOSITORY_ISSUES_COPY.loadFailed)
  })

  it('maps every named credential cause to its copy and recovery action', () => {
    const causes = CREDENTIAL_CAUSE_KINDS.map(kind => CREDENTIAL_CAUSES[kind])
    expect(causes.length).toBeGreaterThanOrEqual(4)
    expect(causes.map(cause => cause.code)).toEqual(expect.arrayContaining(['credential_store_service_missing', 'credential_store_unrecognised']))
    for (const cause of causes) {
      const loadError = ref<string | null>(null)
      setActivePinia(createPinia())
      const tasks = useBackgroundTasksStore()
      const messages = useMessagesStore()
      const context = { props: { repoPath: '/repo' }, state: ref({ kind: 'ready' }), source: ref(ISSUE_SOURCE_IDS.all),
        trackerListReady: ref(false), trackerBindings: ref([]), trackerLoading: ref(false), trackerError: ref(null),
        loadError, background: tasks, messages } as unknown as Parameters<ReturnType<typeof useIssueIntakeRequestsStore>['create']>[0]
      const intake = useIssueIntakeRequestsStore().create(context)
      intake.failure('/repo', false, { code: cause.code, message: 'backend detail' })
      expect(messages.items).toHaveLength(1)
      expect(messages.items[0]?.text).toBe(cause.text)
      expect(messages.items[0]?.detail).toBeUndefined()
      expect(messages.items[0]?.action?.label).toBe(cause.label)
      expect(tasks.failures).toHaveLength(1)
    }
  })

  it('clears the credential cooldown before a manual issue retry', async () => {
    expect(namedCauses).toHaveLength(2)
    for (const cause of namedCauses) {
      const { intake, messages } = createIntake()
      intake.failure('/repo', false, { code: cause.code, message: 'backend detail' })
      ipc.listProviderIssues.mockResolvedValueOnce({ status: 'ok', data: { items: [], nextCursor: null } })
      await messages.items[0]?.action?.run()
      expect(ipc.invoke).toHaveBeenCalledWith('retry_credential_store')
      expect(ipc.listProviderIssues).toHaveBeenCalledOnce()
      expect(ipc.invoke.mock.invocationCallOrder[0]).toBeLessThan(ipc.listProviderIssues.mock.invocationCallOrder[0]!)
      vi.clearAllMocks()
    }
  })

  it('maps automatic issue refresh failures and clears cooldown before retry', async () => {
    expect(namedCauses).toHaveLength(2)
    for (const cause of namedCauses) {
      const { intake, tasks, messages, loadError } = createIntake()
      ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: { code: cause.code, message: 'backend detail' } })
        .mockResolvedValueOnce({ status: 'ok', data: { items: [], nextCursor: null } })
      await intake.loadPage(null, 0, 'sync', true)
      expect(loadError.value).toBe(cause.text)
      expect(tasks.failures).toHaveLength(1)
      expect(tasks.failures[0]?.message).toBe(cause.text)
      expect(messages.items).toHaveLength(1)
      expect(messages.items[0]?.text).toBe(cause.text)
      expect(messages.items[0]?.action?.label).toBe(cause.label)
      await messages.items[0]?.action?.run()
      await flushPromises()
      expect(ipc.invoke).toHaveBeenCalledWith('retry_credential_store')
      expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2)
      expect(ipc.invoke.mock.invocationCallOrder[0]).toBeLessThan(ipc.listProviderIssues.mock.invocationCallOrder[1]!)
      vi.clearAllMocks()
    }
  })

  it('maps a thrown credential failure during automatic refresh', async () => {
    const { intake, tasks, messages, loadError } = createIntake()
    const cause = CREDENTIAL_CAUSES.credentialServiceMissing
    ipc.listProviderIssues.mockRejectedValueOnce({ code: cause.code, message: 'backend detail' })
    await intake.loadPage(null, 0, 'sync', true)
    expect(loadError.value).toBe(cause.text)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.message).toBe(cause.text)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(cause.text)
    expect(messages.items[0]?.action?.label).toBe(cause.label)
  })
})
