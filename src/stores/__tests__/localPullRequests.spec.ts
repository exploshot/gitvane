import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import type { DiffFile, LocalPullRequestRecord } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  createLocalPullRequest: vi.fn(),
  openLocalPullRequest: vi.fn(),
  listLocalPullRequests: vi.fn(),
  readLocalPullRequestDiff: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(commands) }
})

const REPO_PATH = '/work/repository'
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

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.stubGlobal('crypto', { randomUUID: () => '11111111-1111-4111-8111-111111111111' })
})

describe('local pull requests', () => {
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
    expect(store.error).toContain('invalid manifest')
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
    const toast = useToastStore().items.find(item => item.message === LOCAL_PULL_REQUEST_COPY.refreshFailed)
    expect(toast?.action?.label).toBe(LOCAL_PULL_REQUEST_COPY.retryReview)
    expect(tasks.failures.some(task => task.kind === 'pr-load')).toBe(true)
  })

  it('abandons local review tasks and retries when the tab closes', async () => {
    const store = useLocalPullRequestsStore()
    const tasks = useBackgroundTasksStore()
    store.registerReview('pending-tab', { repoPath: REPO_PATH, localPullRequestId: record.id })
    const pending = deferred<unknown>()
    commands.openLocalPullRequest.mockReturnValueOnce(pending.promise)
    const opening = store.loadReview('pending-tab')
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
    expect(tasks.failures).toHaveLength(0)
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
