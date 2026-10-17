import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY } from '@/constants/localPullRequests'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import type { DiffFile, LocalPullRequestRecord } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  createLocalPullRequest: vi.fn(),
  openLocalPullRequest: vi.fn(),
  listLocalPullRequests: vi.fn(),
  readLocalPullRequestDiff: vi.fn(),
  listLocalReviewThreads: vi.fn(),
  replyLocalReviewThread: vi.fn(),
  runLocalChecks: vi.fn(),
  advanceLocalPullRequest: vi.fn(),
  mergeLocalPullRequest: vi.fn(),
  issueJobSequence: vi.fn(),
  getJobProgress: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(commands) }
})

const REPO_PATH = '/work/repository'
const OTHER_REPO_PATH = '/work/other-repository'
const LOCAL_PULL_REQUEST_POPULATION_FLOOR = 1
const record: LocalPullRequestRecord = {
  repository_identity: 'repository-1',
  id: 'local-review-1',
  title: 'Review local work',
  state: 'open',
  base_oid: 'a'.repeat(40),
  head_oid: 'b'.repeat(40),
  revision: 0,
  revision_oid: 'c'.repeat(40),
}
const secondRecord: LocalPullRequestRecord = { ...record, id: 'local-review-2', title: 'Second review' }
const file: DiffFile = {
  context: null,
  contextUnavailableReason: null,
  oldPath: 'src/old.ts',
  newPath: 'src/new.ts',
  status: 'modified',
  binary: false,
  hunks: [],
}

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}

let jobSequence = 0

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: { job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null } }))
  vi.stubGlobal('crypto', { randomUUID: () => '11111111-1111-4111-8111-111111111111' })
})

describe('local pull requests', () => {
  it.each([IPC_JOB_CANCELLED_ERROR_CODE, CREDENTIAL_STORE_PENDING_CODE])(
    'keeps a nonfailure local list result out of Messages: %s', async code => {
      commands.listLocalPullRequests.mockResolvedValueOnce({ status: 'error', error: { code, message: 'List did not complete' } })
      const store = useLocalPullRequestsStore()
      expect(await store.load(REPO_PATH)).toBe(false)
      expect(store.error).toBeNull()
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useToastStore().items).toHaveLength(0)
    })
  it.each(['returned', 'rejected'] as const)('does not report a %s superseded list', async outcome => {
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older local PR list was superseded' }
    if (outcome === 'returned') commands.listLocalPullRequests.mockResolvedValueOnce({ status: 'error', error: failure })
    else commands.listLocalPullRequests.mockRejectedValueOnce(failure)
    commands.listLocalPullRequests.mockResolvedValueOnce({ status: 'ok', data: { kind: 'Listed', data: { records: [record] } } })
    const store = useLocalPullRequestsStore()

    expect(await store.load(REPO_PATH)).toBe(false)
    expect(commands.listLocalPullRequests).toHaveBeenCalledTimes(1)
    expect(store.loaded).toBe(false)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)

    expect(await store.load(REPO_PATH)).toBe(true)
    expect(store.records).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('publishes thread, check, advance and merge failures without duplicate messages', async () => {
    const store = useLocalPullRequestsStore()
    store.registerReview('failure-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const review = store.reviews['failure-tab']
    if (review === undefined) throw new Error('local review state is missing')
    review.record = record
    commands.replyLocalReviewThread.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Reply failed' } })
    commands.runLocalChecks.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Checks failed' } })
    commands.advanceLocalPullRequest.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Advance failed' } })
    commands.mergeLocalPullRequest.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Merge failed' } })

    expect(await store.replyThread('failure-tab', 'thread-1', 'body')).toBe(false)
    expect(await store.runChecks('failure-tab')).toBe(false)
    expect(await store.advance('failure-tab', 'topic')).toBe(false)
    expect(await store.merge('failure-tab', 'squash', 'main')).toBe(false)

    const messages = useMessagesStore().items
    expect(messages).toHaveLength(4)
    expect(messages.map(item => item.text)).toEqual(['Reply failed', 'Checks failed', 'Advance failed', 'Merge failed'])
    expect(messages.every(item => item.count === 1)).toBe(true)
  })

  it('allows another thread load after a successful load', async () => {
    commands.listLocalReviewThreads
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'listed', result: { revisionOid: record.revision_oid, threads: [{ id: 'first' }] } } })
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'listed', result: { revisionOid: record.revision_oid, threads: [{ id: 'second' }] } } })
    const store = useLocalPullRequestsStore()
    store.registerReview('comments-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const review = store.reviews['comments-tab']
    if (review === undefined) throw new Error('local review state is missing')
    review.record = record

    expect(await store.loadThreads('comments-tab')).toBe(true)
    expect(review.threadsLoading).toBe(false)
    expect(await store.loadThreads('comments-tab')).toBe(true)

    expect(commands.listLocalReviewThreads).toHaveBeenCalledTimes(2)
    expect(review.threads.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(review.threads[0]?.id).toBe('second')
  })

  it('does not poll a local pull request list before its submission resolves', async () => {
    const pending = deferred<unknown>()
    commands.listLocalPullRequests.mockReturnValueOnce(pending.promise)
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    const loading = useLocalPullRequestsStore().load(REPO_PATH)
    await vi.waitFor(() => expect(commands.listLocalPullRequests).toHaveBeenCalledOnce())
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
    expect(submitted).not.toHaveBeenCalled()
    expect(commands.getJobProgress).not.toHaveBeenCalled()
    pending.resolve({ status: 'ok', data: { kind: 'Listed', data: { records: [record] } } })
    await loading
    expect(submitted).toHaveBeenCalledOnce()
  })

  it('loads the local pull request list without treating a refusal as empty', async () => {
    commands.listLocalPullRequests.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Listed', data: { records: [record, secondRecord] } },
    })
    const store = useLocalPullRequestsStore()

    expect(await store.load(REPO_PATH)).toBe(true)
    expect(store.records.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(store.records).toEqual([record, secondRecord])
    expect(store.loaded).toBe(true)

    commands.listLocalPullRequests.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Refused', data: { reason: { kind: 'Corrupt', data: { cause: 'invalid manifest' } } } },
    })
    expect(await store.load(REPO_PATH)).toBe(false)
    expect(store.loaded).toBe(false)
    expect(store.error).toBe(LOCAL_PULL_REQUEST_COPY.loadFailed('Local pull request metadata is corrupt: invalid manifest'))
    expect(useMessagesStore().items[0]?.detail).toContain('invalid manifest')
    expect(useMessagesStore().items[0]?.text).toContain('invalid manifest')
    expect(useToastStore().items).toEqual([])
  })

  it('names an IPC failure in the local list message', async () => {
    const reason = 'Local pull request projection store is unavailable'
    commands.listLocalPullRequests.mockResolvedValue({ status: 'error', error: { code: 'storage', message: reason } })
    const store = useLocalPullRequestsStore()

    expect(await store.load(REPO_PATH)).toBe(false)
    expect(store.error).toBe(LOCAL_PULL_REQUEST_COPY.loadFailed(reason))
    expect(useMessagesStore().items[0]?.text).toContain(reason)
    expect(useToastStore().items).toEqual([])
  })

  it('updates one scoped local list message when a retry fails differently', async () => {
    const store = useLocalPullRequestsStore()
    commands.listLocalPullRequests.mockResolvedValueOnce({ status: 'error',
      error: { code: 'validation', message: 'repository path rejected' } })
    commands.listLocalPullRequests.mockResolvedValueOnce({ status: 'error',
      error: { code: 'storage', message: 'local metadata unavailable' } })

    expect(await store.load(REPO_PATH)).toBe(false)
    const original = useMessagesStore().items[0]
    if (original === undefined) throw new Error('local list message is missing')
    expect(await store.load(REPO_PATH)).toBe(false)

    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      id: original.id, count: 2,
      identity: { kind: 'localPullRequests', subject: JSON.stringify([REPO_PATH, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY]) },
      text: LOCAL_PULL_REQUEST_COPY.loadFailed('local metadata unavailable'),
      detail: 'local metadata unavailable',
      failure: expect.objectContaining({ code: 'storage' }),
      action: expect.objectContaining({ label: LOCAL_PULL_REQUEST_COPY.refresh }),
    })])
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useToastStore().items).toEqual([])
  })

  it('shows the repository grant failure from the typed local list IPC error', async () => {
    const reason = 'Repository access is unavailable in this session. Reopen the repository to grant access.'
    commands.listLocalPullRequests.mockResolvedValue({
      status: 'error', error: { code: 'repository_not_in_session', message: reason },
    })
    const store = useLocalPullRequestsStore()

    expect(await store.load(REPO_PATH)).toBe(false)
    expect(store.error).toBe(LOCAL_PULL_REQUEST_COPY.loadFailed(reason))
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      key: `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:${REPO_PATH}`,
      identity: { kind: 'localPullRequests', subject: JSON.stringify([REPO_PATH, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY]) },
      text: LOCAL_PULL_REQUEST_COPY.loadFailed(reason),
      detail: reason,
      action: expect.objectContaining({ label: LOCAL_PULL_REQUEST_COPY.refresh }),
    })])
    expect(useToastStore().items).toEqual([])
  })

  it('maps a validation error to one retryable message and background failure', async () => {
    const raw = 'validation rejected input: repository path must identify its working directory'
    commands.listLocalPullRequests.mockResolvedValue({
      status: 'error',
      error: { code: 'validation', message: raw },
    })
    const store = useLocalPullRequestsStore()

    expect(await store.load(REPO_PATH)).toBe(false)
    expect(commands.listLocalPullRequests).toHaveBeenCalledWith({ repository_path: REPO_PATH },
      expect.objectContaining({ queryKey: expect.stringContaining(REPO_PATH), sequence: 1 }))
    expect(store.error).toBe(LOCAL_PULL_REQUEST_COPY.invalidRepository)
    expect(store.error).not.toContain(raw)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      key: `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:${REPO_PATH}`,
      identity: { kind: 'localPullRequests', subject: JSON.stringify([REPO_PATH, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY]) },
      severity: 'error',
      text: LOCAL_PULL_REQUEST_COPY.invalidRepository,
      detail: raw,
      action: expect.objectContaining({ label: LOCAL_PULL_REQUEST_COPY.refresh }),
    })])
    expect(useToastStore().items).toEqual([])
    const tasks = useBackgroundTasksStore()
    expect(tasks.failures.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(tasks.failures[0]?.message).toBe(LOCAL_PULL_REQUEST_COPY.invalidRepository)
    expect(tasks.failures[0]?.retry).not.toBeNull()

    commands.listLocalPullRequests.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Listed', data: { records: [record] } },
    })
    const message = useMessagesStore().items[0]
    if (message === undefined) throw new Error('local pull request message is missing')
    await useMessagesStore().act(message.id)
    expect(store.records.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(store.loaded).toBe(true)
    expect(useToastStore().items).toEqual([])
    expect(useMessagesStore().items).toEqual([])
    expect(tasks.failures).toEqual([])
  })

  it('keeps a validation failure out of the card and includes backend details in the message', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const raw = 'validation rejected input: repository path must identify its working directory'
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    commands.listLocalPullRequests.mockResolvedValueOnce({
      status: 'error',
      error: { code: 'validation', message: raw },
    })
    await useLocalPullRequestsStore().load(REPO_PATH)
    await flushPromises()

    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error',
      text: LOCAL_PULL_REQUEST_COPY.invalidRepository,
      detail: raw,
    })])
    expect(useToastStore().items).toEqual([])
  })

  it('retains local pull request failures when a repository closes after leaving PRs', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const workspace = useWorkspaceStore()
    const tabId = workspace.openRepositoryTab(REPO_PATH)
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    const store = useLocalPullRequestsStore()
    const raw = 'validation rejected input: repository path must identify its working directory'
    const failure = { status: 'error', error: { code: 'validation', message: raw } }
    commands.listLocalPullRequests.mockResolvedValueOnce(failure)
    expect(await store.load(REPO_PATH)).toBe(false)
    expect(useMessagesStore().items).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(useToastStore().items).toEqual([])
    expect(useBackgroundTasksStore().failures).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR)

    workspace.closeTab(tabId)
    expect(store.repoPath).toBeNull()
    expect(store.loading).toBe(false)
    expect(useBackgroundTasksStore().tasks).toEqual([])
    expect(useBackgroundTasksStore().failures).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(useToastStore().items).toEqual([])
    expect(useMessagesStore().items).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR)

    const reopenedTab = workspace.openRepositoryTab(REPO_PATH)
    repository.repoPath = REPO_PATH
    let resolveLoad!: (value: unknown) => void
    commands.listLocalPullRequests.mockReturnValueOnce(new Promise<unknown>(done => { resolveLoad = done }))
    void store.load(REPO_PATH)
    await vi.waitFor(() => expect(useBackgroundTasksStore().tasks).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR))

    workspace.closeTab(reopenedTab)
    resolveLoad(failure)
    await flushPromises()
    expect(store.error).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(useToastStore().items).toEqual([])
    expect(useMessagesStore().items).toHaveLength(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
  })

  it('creates a branch-backed local pull request and exposes a refusal', async () => {
    commands.createLocalPullRequest.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Created', data: { record, projection: { kind: 'Current' } } },
    })
    const store = useLocalPullRequestsStore()
    store.repoPath = REPO_PATH

    expect(await store.create(REPO_PATH, { title: record.title, baseRef: 'main', headRef: 'feature' })).toEqual(record)
    expect(commands.createLocalPullRequest).toHaveBeenCalledWith(expect.objectContaining({
      repository_path: REPO_PATH,
      title: record.title,
      base: { kind: 'Branch', data: { name: 'main' } },
      head: { kind: 'Branch', data: { name: 'feature' } },
    }))
    expect(store.records.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)

    commands.createLocalPullRequest.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Refused', data: { reason: { kind: 'Busy' } } },
    })
    expect(await store.create(REPO_PATH, { title: 'Refused', baseRef: 'main', headRef: 'feature' })).toBeNull()
    expect(store.createError).toContain('changed')
    expect(useMessagesStore().items).toMatchObject([{ text: store.createError, count: 1 }])
  })

  it('publishes one create failure with the full modal mounted', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: REPO_PATH, branches: [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null,
        targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'feature', fullName: 'refs/heads/feature', kind: 'localBranch', remoteName: null,
        targetSha: 'b'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 },
    ] })
    useLocalPullRequestsStore().repoPath = REPO_PATH
    commands.createLocalPullRequest.mockResolvedValueOnce({ status: 'error', error: { code: 'storage', message: 'Create failed' } })
    const wrapper = mount(GcLocalPullRequests, { props: { open: true }, global: { plugins: [pinia], stubs: { teleport: true } } })
    await wrapper.get('input').setValue('Review')
    const create = wrapper.findAll('button').find(button => button.text() === LOCAL_PULL_REQUEST_COPY.create)
    if (create === undefined) throw new Error('Create button is missing')

    await create.trigger('click')
    await flushPromises()

    expect(useMessagesStore().items).toMatchObject([{ text: 'Create failed', count: 1 }])
    wrapper.unmount()
  })

  it('releases a pending create lock on repository switch without clearing a newer lock', async () => {
    const pendingFirstCreate = deferred<unknown>()
    const pendingSecondCreate = deferred<unknown>()
    commands.createLocalPullRequest
      .mockReturnValueOnce(pendingFirstCreate.promise)
      .mockReturnValueOnce(pendingSecondCreate.promise)
    commands.listLocalPullRequests.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Listed', data: { records: [secondRecord] } },
    })
    const store = useLocalPullRequestsStore()
    store.repoPath = REPO_PATH
    const firstCreate = store.create(REPO_PATH, { title: record.title, baseRef: 'main', headRef: 'feature' })

    expect(await store.load(OTHER_REPO_PATH)).toBe(true)
    expect(store.creating).toBe(false)
    const secondCreate = store.create(OTHER_REPO_PATH, { title: secondRecord.title, baseRef: 'main', headRef: 'feature' })
    expect(commands.createLocalPullRequest).toHaveBeenCalledTimes(2)
    expect(store.creating).toBe(true)

    pendingFirstCreate.resolve({
      status: 'ok',
      data: { kind: 'Created', data: { record, projection: { kind: 'Current' } } },
    })

    expect(await firstCreate).toBeNull()
    expect(store.repoPath).toBe(OTHER_REPO_PATH)
    expect(store.records).toEqual([secondRecord])
    expect(store.creating).toBe(true)

    pendingSecondCreate.resolve({
      status: 'ok',
      data: { kind: 'Created', data: { record: secondRecord, projection: { kind: 'Current' } } },
    })
    expect(await secondCreate).toEqual(secondRecord)
    expect(store.creating).toBe(false)
  })

  it('releases a pending create lock on same-repository reload', async () => {
    const pendingFirstCreate = deferred<unknown>()
    const pendingSecondCreate = deferred<unknown>()
    commands.createLocalPullRequest
      .mockReturnValueOnce(pendingFirstCreate.promise)
      .mockReturnValueOnce(pendingSecondCreate.promise)
    commands.listLocalPullRequests.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Listed', data: { records: [record] } },
    })
    const store = useLocalPullRequestsStore()
    store.repoPath = REPO_PATH
    const firstCreate = store.create(REPO_PATH, { title: record.title, baseRef: 'main', headRef: 'feature' })
    expect(store.creating).toBe(true)

    expect(await store.load(REPO_PATH)).toBe(true)
    expect(store.creating).toBe(false)
    expect(store.creatingGeneration).toBeNull()
    const secondCreate = store.create(REPO_PATH, { title: secondRecord.title, baseRef: 'main', headRef: 'feature' })
    expect(commands.createLocalPullRequest).toHaveBeenCalledTimes(2)
    expect(store.creating).toBe(true)

    pendingFirstCreate.resolve({
      status: 'ok',
      data: { kind: 'Created', data: { record, projection: { kind: 'Current' } } },
    })
    expect(await firstCreate).toBeNull()
    expect(store.creating).toBe(true)
    expect(store.records.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(store.records).toEqual([record])

    pendingSecondCreate.resolve({
      status: 'ok',
      data: { kind: 'Created', data: { record: secondRecord, projection: { kind: 'Current' } } },
    })
    expect(await secondCreate).toEqual(secondRecord)
    expect(store.creating).toBe(false)
  })

  it('does not poll a local review before open submission resolves', async () => {
    const pending = deferred<unknown>()
    const pendingDiff = deferred<unknown>()
    commands.openLocalPullRequest.mockReturnValueOnce(pending.promise)
    commands.readLocalPullRequestDiff.mockReturnValueOnce(pendingDiff.promise)
    const store = useLocalPullRequestsStore()
    store.registerReview('pending-open', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    const loading = store.loadReview('pending-open')
    await vi.waitFor(() => expect(commands.openLocalPullRequest).toHaveBeenCalledOnce())
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
    expect(submitted).not.toHaveBeenCalled()
    expect(commands.getJobProgress).not.toHaveBeenCalled()
    pending.resolve({ status: 'ok', data: { kind: 'Found', data: { record } } })
    await vi.waitFor(() => expect(commands.readLocalPullRequestDiff).toHaveBeenCalledOnce())
    expect(submitted).toHaveBeenCalledOnce()
    pendingDiff.resolve({ status: 'ok', data: { kind: 'Found', data: { diff: { record, files: [file] } } } })
    await loading
  })

  it('does not poll review threads before their submission resolves', async () => {
    const pending = deferred<unknown>()
    commands.listLocalReviewThreads.mockReturnValueOnce(pending.promise)
    const store = useLocalPullRequestsStore()
    store.registerReview('pending-threads', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const review = store.reviews['pending-threads']
    if (review === undefined) throw new Error('local review state is missing')
    review.record = record
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    const loading = store.loadThreads('pending-threads')
    await vi.waitFor(() => expect(commands.listLocalReviewThreads).toHaveBeenCalledOnce())
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
    expect(submitted).not.toHaveBeenCalled()
    expect(commands.getJobProgress).not.toHaveBeenCalled()
    pending.resolve({ status: 'ok', data: { kind: 'listed', result: { revisionOid: record.revision_oid, threads: [] } } })
    await loading
    expect(submitted).toHaveBeenCalledOnce()
  })

  it('opens the authoritative record before rendering its revision-bound diff', async () => {
    commands.openLocalPullRequest.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Found', data: { record } },
    })
    commands.readLocalPullRequestDiff.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Found', data: { diff: { record, files: [file] } } },
    })
    const store = useLocalPullRequestsStore()
    store.registerReview('tab-1', { repoPath: REPO_PATH, localPullRequestId: record.id })

    expect(await store.loadReview('tab-1')).toBe(true)
    const loadedReview = store.reviews['tab-1']
    if (loadedReview === undefined) throw new Error('local review state is missing')
    expect(loadedReview.files.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(loadedReview.files).toEqual([file])
    expect(commands.readLocalPullRequestDiff).toHaveBeenCalledWith({
      repository_path: REPO_PATH,
      id: record.id,
      expected_revision_oid: record.revision_oid,
    })
  })

  it('reloads visible comments after refreshing a local review', async () => {
    commands.openLocalPullRequest.mockResolvedValue({
      status: 'ok', data: { kind: 'Found', data: { record } },
    })
    commands.readLocalPullRequestDiff.mockResolvedValue({
      status: 'ok', data: { kind: 'Found', data: { diff: { record, files: [file] } } },
    })
    const lateThreads = deferred<unknown>()
    commands.listLocalReviewThreads
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'listed', result: { revisionOid: record.revision_oid, threads: [{ id: 'before' }] } } })
      .mockReturnValueOnce(lateThreads.promise)
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'listed', result: { revisionOid: record.revision_oid, threads: [{ id: 'after' }] } } })
    const store = useLocalPullRequestsStore()
    store.registerReview('comments-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const review = store.reviews['comments-tab']
    if (review === undefined) throw new Error('local review state is missing')
    review.record = record
    store.showSection('comments-tab', 'comments')
    expect(await store.loadThreads('comments-tab')).toBe(true)
    expect(review.threads.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)

    const staleLoad = store.loadThreads('comments-tab')
    expect(await store.loadReview('comments-tab')).toBe(true)
    lateThreads.resolve({ status: 'ok', data: { kind: 'listed', result: { revisionOid: record.revision_oid, threads: [{ id: 'stale' }] } } })
    expect(await staleLoad).toBe(false)
    expect(commands.listLocalReviewThreads).toHaveBeenCalledTimes(3)
    expect(review.section).toBe('comments')
    expect(review.threads.length).toBeGreaterThanOrEqual(LOCAL_PULL_REQUEST_POPULATION_FLOOR)
    expect(review.threads[0]?.id).toBe('after')
  })

  it('preserves a cached local review and offers retry through a toast after refresh failure', async () => {
    const store = useLocalPullRequestsStore()
    const tasks = useBackgroundTasksStore()
    store.registerReview('cached-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const cached = store.reviews['cached-tab']
    if (cached === undefined) throw new Error('local review state is missing')
    cached.record = record
    cached.files = [file]
    commands.openLocalPullRequest.mockResolvedValueOnce({
      status: 'error', error: { code: 'provider', message: 'Unavailable' },
    })

    await store.loadReview('cached-tab')

    expect(cached.record).toBe(record)
    expect(cached.files).toEqual([file])
    expect(cached.error).toBeNull()
    const message = useMessagesStore().items.find(item => item.text === LOCAL_PULL_REQUEST_COPY.refreshFailed)
    expect(message?.action?.label).toBe(LOCAL_PULL_REQUEST_COPY.retryReview)
    expect(tasks.failures.some(task => task.kind === 'pr-load')).toBe(true)
  })

  it('abandons pending local review work and retains failure when the tab closes', async () => {
    const store = useLocalPullRequestsStore()
    const tasks = useBackgroundTasksStore()
    store.registerReview('pending-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const pending = deferred<unknown>()
    commands.openLocalPullRequest.mockReturnValueOnce(pending.promise)
    const opening = store.loadReview('pending-tab')
    await vi.waitFor(() => expect(commands.openLocalPullRequest).toHaveBeenCalledOnce())
    expect(tasks.tasks).toHaveLength(1)
    store.closeReview('pending-tab')
    expect(tasks.tasks).toHaveLength(0)
    pending.resolve({ status: 'ok', data: { kind: 'Found', data: { record } } })
    await opening
    expect(tasks.tasks).toHaveLength(0)

    store.registerReview('failed-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    commands.openLocalPullRequest.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Unavailable' } })
    await store.loadReview('failed-tab')
    expect(tasks.failures).toHaveLength(1)
    store.closeReview('failed-tab')
    expect(tasks.failures).toHaveLength(1)
    expect(useMessagesStore().items.some(item => item.text === 'Unavailable')).toBe(true)
  })

  it('changes a review section by tab id and ignores missing reviews', () => {
    const store = useLocalPullRequestsStore()
    store.registerReview('tab-1', { repoPath: REPO_PATH, localPullRequestId: record.id })

    store.showSection('tab-1', 'comments')

    const activeReview = store.reviews['tab-1']
    if (activeReview === undefined) throw new Error('local review state is missing')
    expect(activeReview.section).toBe('comments')
    expect(() => store.showSection('missing-tab', 'checks')).not.toThrow()
  })

  it('selects or clears a review file by tab id and ignores missing reviews', () => {
    const store = useLocalPullRequestsStore()
    store.registerReview('tab-1', { repoPath: REPO_PATH, localPullRequestId: record.id })

    store.selectFile('tab-1', file.newPath)
    const activeReview = store.reviews['tab-1']
    if (activeReview === undefined) throw new Error('local review state is missing')
    expect(activeReview.selectedPath).toBe(file.newPath)

    store.selectFile('tab-1', null)
    expect(activeReview.selectedPath).toBeNull()
    expect(() => store.selectFile('missing-tab', file.newPath)).not.toThrow()
  })
})
