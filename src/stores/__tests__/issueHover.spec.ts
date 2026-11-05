import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { commands } from '@/api/ipcCommands'
import { getIssueTrackerPreview } from '@/api/issuePreview'
import { issueReferences } from '@/composables/issueReferences'
import { ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { useIssueHoverStore } from '@/stores/issueHover'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import type {
  ProviderChangeRequest, ProviderCheckPage, ProviderIssue, ProviderReferenceOutcome,
  ProviderRepository, TrackerIssueOutcome,
} from '@/types/generated/bindings'

const repository: ProviderRepository = { connectionId: 'github', remoteId: '42', fullPath: 'owner/repo',
  webUrl: 'https://github.com/owner/repo', canWrite: false }
const active = () => true
const controller = new AbortController()

vi.mock('@/api/issuePreview', () => ({ getIssueTrackerPreview: vi.fn(), warmIssueTrackerPreviews: vi.fn() }))

beforeEach(() => { setActivePinia(createPinia()); vi.restoreAllMocks() })

it('publishes one message when a numeric reference has no provider target', async () => {
  const store = useIssueHoverStore()
  const references = issueReferences('#2', [], { connectionId: repository.connectionId, fullPath: repository.fullPath })
  expect(references).toHaveLength(1)
  const reference = references[0]!
  const first = await store.lookup(reference, null, '/repo', controller.signal, active, 'repository')
  const second = await store.lookup(reference, null, '/repo', controller.signal, active, 'repository')
  expect([first.kind, second.kind]).toEqual(['unavailable', 'unavailable'])
  const failures = useMessagesStore().items.filter(item => item.failure?.kind === 'issues')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.count).toBe(1)
  expect(failures[0]?.action?.label).toBeUndefined()
})

it.each(['provider', 'credential'] as const)(
  'publishes repository-view %s mapping failures and dismisses them after a successful retry', async code => {
    const read = vi.spyOn(commands, 'mapProviderRepository')
      .mockResolvedValueOnce({ status: 'error', error: { code, message: 'Mapping failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: repository })
    const store = useIssueHoverStore()
    const retry = vi.fn(async () => undefined)
    const failure = await store.mapRepository('github', 'owner/repo', '42', '/repo', 'repository', active, retry)
    expect(failure).toBeNull()
    expect(read).toHaveBeenCalledWith('github', 'owner/repo', '42')
    const messages = useMessagesStore()
    const key = `issue-source:${JSON.stringify(['provider', '/repo', 'github', 'mapping', 'owner/repo'])}`
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key, failure: { kind: 'issues', code } })
    expect(messages.items[0]?.action?.run).toBe(retry)
    expect(await store.mapRepository('github', 'owner/repo', '42', '/repo', 'repository', active, retry)).toEqual(repository)
    expect(messages.items).toHaveLength(0)
  })

it('publishes a mapping failure only once when the following lookup has no target', async () => {
  vi.spyOn(commands, 'mapProviderRepository')
    .mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Mapping failed' } })
  const store = useIssueHoverStore()
  const mapped = await store.mapRepository('github', 'owner/repo', '42', '/repo', 'repository', active)
  expect(mapped).toBeNull()
  const before = useMessagesStore().items.map(item => item.key)
  expect(before).toHaveLength(1)
  const result = await store.lookup({ connectionId: 'github', issueId: '#2' }, mapped,
    '/repo', controller.signal, active, 'repository')
  expect(result.kind).toBe('unavailable')
  store.outcome('/repo', 'context', result)
  expect(useMessagesStore().items.map(item => item.key)).toEqual(before)
})

it('reports a provider mapping whose remote identity changed', async () => {
  vi.spyOn(commands, 'mapProviderRepository').mockResolvedValue({ status: 'ok', data: repository })
  const result = await useIssueHoverStore().mapRepository('github', 'owner/repo', 'other', '/repo', 'repository', active)
  expect(result).toBeNull()
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages).toEqual([expect.objectContaining({
    failure: expect.objectContaining({ kind: 'issues' }),
  })])
})

it.each([
  ['#2', false, 'issue', 'provider'],
  ['#2', false, 'pullRequest', 'pullRequest'],
  ['!2', true, 'pullRequest', 'pullRequest'],
] as const)('routes %s to a typed %s outcome', async (issueId, mergeRequest, kind, expected) => {
  const issue: ProviderIssue = { number: 2, id: '2', title: 'Fix', author: 'alice', state: 'open', assignee: null,
    assignees: [], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/2',
    updatedAtMillis: null, description: null, commentCount: null }
  const request: ProviderChangeRequest = { id: '2', number: 2, title: 'Pull', body: '', state: 'open', draft: false,
    author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/2', updatedAt: '' }
  const page: ProviderCheckPage = { items: [], nextCursor: null, diagnostics: [] }
  const read = vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok', data: kind === 'issue'
    ? { kind, issue } : { kind, request, checks: page, statuses: page, reviewDecision: 'reviewRequired', diagnostics: [] } })
  const references = issueReferences(issueId, [], { connectionId: repository.connectionId,
    fullPath: repository.fullPath, kind: mergeRequest ? 'gitLab' : 'gitHub' })
  expect(references).toHaveLength(1)
  const result = await useIssueHoverStore().lookup(references[0]!, repository,
    '/repo', controller.signal, active, 'repository')
  expect(read).toHaveBeenCalledWith(repository, 2, mergeRequest)
  expect(result.kind).toBe(expected)
  expect(useMessagesStore().items).toHaveLength(0)
})

it.each([{ connectionIds: ['tracker'] }, { connectionIds: ['other', 'tracker'] }] as const)(
  'preserves a tracker sign-in outcome for $connectionIds and publishes its message centrally', async ({ connectionIds }) => {
    vi.mocked(getIssueTrackerPreview).mockImplementation(async (_path, connectionId, issueId) => {
      const data: TrackerIssueOutcome = connectionId === 'tracker' ? { kind: 'signInRequired', connectionId, issueId }
        : { kind: 'notFound', connectionId, issueId }
      return { status: 'ok', data }
    })
    const store = useIssueHoverStore()
    const reference = { connectionId: 'tracker', issueId: 'NGG-2', connectionIds: [...connectionIds] }
    const result = await store.lookup(reference, null, '/repo', controller.signal, active, 'repository')
    expect(result).toEqual({ kind: 'signInRequired', connectionId: 'tracker', issueId: 'NGG-2' })
    expect(useMessagesStore().items).toHaveLength(0)
    const retry = vi.fn(async () => undefined)
    store.outcome('/repo', 'context', result, retry)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages).toEqual([expect.objectContaining({
      text: ISSUE_HOVER_COPY.signInRequired, action: expect.objectContaining({ run: retry }),
    })])
  })

it('keeps the tracker sign-in message when another tracker is unavailable', async () => {
  vi.mocked(getIssueTrackerPreview).mockImplementation(async (_path, connectionId, issueId) => {
    const data: TrackerIssueOutcome = connectionId === 'tracker' ? { kind: 'signInRequired', connectionId, issueId }
      : { kind: 'unavailable', connectionId, issueId, reason: 'network' }
    return { status: 'ok', data }
  })
  const store = useIssueHoverStore()
  const reference = { connectionId: 'tracker', issueId: 'NGG-2', connectionIds: ['other', 'tracker'] }
  const result = await store.lookup(reference, null, '/repo', controller.signal, active, 'repository')
  expect(result.kind).toBe('signInRequired')
  const messages = useMessagesStore()
  const failures = messages.items.filter(item => item.failure?.kind === 'tracker-issues')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.failure?.provider).toBe('other')
  store.outcome('/repo', 'context', result)
  expect(messages.items).toHaveLength(2)
  expect(messages.items.filter(item => item.text === ISSUE_HOVER_COPY.signInRequired)).toHaveLength(1)
})

it('rejects a pull detail for a different number and publishes the failure', async () => {
  const request: ProviderChangeRequest = { id: '3', number: 3, title: 'Wrong pull', body: '', state: 'open', draft: false,
    author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/3', updatedAt: '' }
  const page: ProviderCheckPage = { items: [], nextCursor: null, diagnostics: [] }
  vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok', data: {
    kind: 'pullRequest', request, checks: page, statuses: page, reviewDecision: null, diagnostics: [] } })
  const result = await useIssueHoverStore().lookup({ connectionId: 'github', issueId: '#2' }, repository,
    '/repo', controller.signal, active, 'repository')
  expect(result.kind).toBe('unavailable')
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(1)
})

it.each(['state', 'reviewDecision', 'diagnostic', 'checkDiagnostic'] as const)(
  'rejects malformed pull request %s before rendering', async field => {
    const request: ProviderChangeRequest = { id: '2', number: 2, title: 'Pull', body: '', state: 'open', draft: false,
      author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
      baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/2', updatedAt: '' }
    const page: ProviderCheckPage = { items: [], nextCursor: null, diagnostics: [] }
    const data: Record<string, unknown> = { kind: 'pullRequest', request, checks: page, statuses: page,
      reviewDecision: null, diagnostics: [] }
    if (field === 'state') data.request = { ...request, state: 'unknown' }
    if (field === 'reviewDecision') data.reviewDecision = 'unknown'
    if (field === 'diagnostic') data.diagnostics = [null]
    if (field === 'checkDiagnostic') data.checks = { ...page, diagnostics: [null] }
    vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok',
      data: data as unknown as ProviderReferenceOutcome })
    const result = await useIssueHoverStore().lookup({ connectionId: 'github', issueId: '#2' }, repository,
      '/repo', controller.signal, active, 'repository')
    expect(result).toMatchObject({ kind: 'unavailable', reason: 'invalidResponse' })
    expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(1)
  })

it('keeps the pull request visible when check facts fail and reports that failure centrally', async () => {
  const request: ProviderChangeRequest = { id: '2', number: 2, title: 'Pull', body: '', state: 'open', draft: false,
    author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/2', updatedAt: '' }
  vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok', data: {
    kind: 'pullRequest', request, checks: null, statuses: null, reviewDecision: null,
    diagnostics: [{ kind: 'checks', message: 'Provider check read failed' }] } })
  const result = await useIssueHoverStore().lookup({ connectionId: 'github', issueId: '#2' }, repository,
    '/repo', controller.signal, active, 'repository')
  expect(result.kind).toBe('pullRequest')
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(1)
})

it.each([
  { kind: 'notFound', connectionId: 'tracker', issueId: 'NGG-2' },
  { kind: 'signInRequired', connectionId: 'tracker', issueId: 'NGG-2' },
  { kind: 'unavailable', connectionId: 'tracker', issueId: 'NGG-2', reason: 'network' as const },
] as const)('publishes one retriable message for %s', value => {
  const store = useIssueHoverStore()
  const retry = vi.fn(async () => undefined)
  store.outcome('/repo', 'context', value, retry)
  store.outcome('/repo', 'context', value, retry)
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]?.count).toBe(1)
  expect(messages[0]?.action?.run).toBe(retry)
})
