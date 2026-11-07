import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { multiplanApi } from '@/api/multiplan'
import type { MultiplanQuestionDraft } from '@/api/multiplan'
import { useMultiplanStore } from '@/stores/multiplan'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { MULTIPLAN_COPY } from '@/constants/multiplan'
import { multiplanAnalysis, multiplanPr, multiplanQuestion } from '@/tests/support/multiplanFixtures'
import type { MultiplanAnalysis, MultiplanApprovalReceipt, MultiplanPr } from '@/types/generated/bindings'

vi.mock('@/api/multiplan', () => ({ multiplanApi: {
  list: vi.fn(), show: vi.fn(), answer: vi.fn(), approve: vi.fn(), markRead: vi.fn(), window: vi.fn(), create: vi.fn(),
  nearby: vi.fn(), addProvider: vi.fn(), createFromStack: vi.fn(), ask: vi.fn(), resolveSuggestion: vi.fn(),
} }))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands({}) }
})

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}

function questionDraft(): MultiplanQuestionDraft {
  return { prompt: 'Which scope?', options: ['Core', 'All'], recommendedOptionIndex: 1,
    recommendationNote: 'Include the migration', required: false }
}

const CONTEXT_RANKINGS: Record<string, [string, number][]> = {
  none: [['pr-3', 3], ['pr-1', 3], ['pr-2', 3]],
  'pr-1': [['pr-1', 0], ['pr-2', 1], ['pr-3', 2]],
  'pr-2': [['pr-2', 0], ['pr-1', 1], ['pr-3', 3]],
}

function contextAnalysis(currentPrId: string | null): MultiplanAnalysis {
  const value = multiplanAnalysis()
  value.snapshot.prs = [multiplanPr({ id: 'pr-1', key: 'GV-1', repositoryId: 'repo-1', groupId: 'group-1' }),
    multiplanPr({ id: 'pr-2', key: 'GV-2', repositoryId: 'repo-2', groupId: 'group-1' }),
    multiplanPr({ id: 'pr-3', key: 'GV-3', repositoryId: 'repo-1', groupId: 'group-2' })]
  const template = value.next[0]!
  value.next = CONTEXT_RANKINGS[currentPrId ?? 'none']!.map(([prId, contextSwitchCost]) =>
    ({ ...template, prId, key: value.snapshot.prs.find(pr => pr.id === prId)!.key, reason: { ...template.reason, contextSwitchCost } }))
  return value
}

function providerIdentity(remotePullRequestId: string) {
  return { providerAccountId: 'account', repositoryRemoteId: 'remote', remotePullRequestId }
}

function withProviderPrs(identities: ReturnType<typeof providerIdentity>[], revision: number): MultiplanAnalysis {
  const value = multiplanAnalysis()
  value.snapshot.multiplan.revision = revision
  value.snapshot.prs = [...value.snapshot.prs, ...identities.map(identity => multiplanPr({
    id: `provider-${identity.remotePullRequestId}`, key: `GH-${identity.remotePullRequestId}`,
    source: { kind: 'provider', identity } }))]
  return value
}

const ranking = (value: MultiplanAnalysis | null) => value?.next.map(item => [item.prId, item.reason.contextSwitchCost])

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  const fixture = multiplanAnalysis()
  vi.mocked(multiplanApi.list).mockResolvedValue([fixture.snapshot.multiplan])
  vi.mocked(multiplanApi.show).mockResolvedValue(fixture)
  vi.mocked(multiplanApi.nearby).mockResolvedValue([])
})

describe('Multiplan store', () => {
  it('loads saved unavailable PRs while reporting progress through Background jobs', async () => {
    const store = useMultiplanStore()
    const tasks = useBackgroundTasksStore()
    const response = deferred<MultiplanAnalysis>()
    const fixture = multiplanAnalysis()
    const pr = fixture.snapshot.prs[0]!
    pr.repositoryState = { kind: 'unavailable', reason: 'missing' }
    vi.mocked(multiplanApi.show).mockReturnValue(response.promise)
    const loading = store.initialize()
    await vi.waitFor(() => expect(multiplanApi.show).toHaveBeenCalledOnce())
    expect(tasks.tasks.length).toBeGreaterThan(0)
    response.resolve(fixture)
    expect(await loading).toBe(true)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    expect(store.analysis?.snapshot.prs[0]?.repositoryState.kind).toBe('unavailable')
    expect(tasks.tasks).toHaveLength(0)
  })

  it('opens and navigates PRs without marking anything read', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const prs = store.analysis!.snapshot.prs
    expect(prs.length).toBeGreaterThan(0)
    store.openPr(prs[0]!.id)
    expect(store.selectedPr?.id).toBe(prs[0]!.id)
    expect(multiplanApi.markRead).not.toHaveBeenCalled()
  })

  it('ignores a late response from a previously selected multiplan', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const late = deferred<MultiplanAnalysis>()
    const first = multiplanAnalysis()
    const second = multiplanAnalysis()
    second.snapshot.multiplan.id = 'multiplan-2'
    store.multiplans.push(second.snapshot.multiplan)
    vi.mocked(multiplanApi.show).mockReturnValueOnce(late.promise).mockResolvedValueOnce(second)
    const loading = store.load()
    expect(await store.select(second.snapshot.multiplan.id)).toBe(true)
    late.resolve(first)
    expect(await loading).toBe(false)
    expect(store.analysis?.snapshot.multiplan.id).toBe(second.snapshot.multiplan.id)
    expect(store.loading).toBe(false)
  })

  it('retains saved content on refresh failure and publishes one message', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis
    vi.mocked(multiplanApi.show).mockRejectedValueOnce(new Error('repository unavailable'))
    expect(await store.load()).toBe(false)
    expect(store.analysis).toBe(saved)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.filter(item => item.text === 'repository unavailable')).toHaveLength(1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('answers the displayed revision and exact question hash then reloads backend analysis', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const snapshot = store.analysis!.snapshot
    const question = snapshot.questions[0]!
    expect(snapshot.questions.length).toBeGreaterThan(0)
    expect(question.options.length).toBeGreaterThan(0)
    const updated = multiplanAnalysis()
    updated.snapshot.multiplan.revision++
    vi.mocked(multiplanApi.show).mockResolvedValueOnce(updated)
    expect(await store.answer(question.prId!, question.id, question.options[0]!.id, 'decision')).toBe(true)
    expect(multiplanApi.answer).toHaveBeenCalledWith({ multiplanId: snapshot.multiplan.id, prId: question.prId,
      questionId: question.id, optionId: question.options[0]!.id, note: 'decision',
      expectedRevision: snapshot.multiplan.revision, expectedQuestionHash: question.contentHash })
    expect(store.analysis?.snapshot.multiplan.revision).toBe(updated.snapshot.multiplan.revision)
  })

  it('rejects an unknown question locally and preserves the saved revision', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis
    expect(saved!.snapshot.prs.length).toBeGreaterThan(0)
    expect(await store.answer(saved!.snapshot.prs[0]!.id, 'missing', 'option', null)).toBe(false)
    expect(multiplanApi.answer).not.toHaveBeenCalled()
    expect(store.analysis).toBe(saved)
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
  })

  it('asks for the selected PR at the displayed revision and refreshes the backend question counts', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.prs.length).toBeGreaterThan(0)
    expect(saved.snapshot.questions).toHaveLength(1)
    const pr = saved.snapshot.prs[0]!
    const updated = multiplanAnalysis()
    updated.snapshot.multiplan.revision++
    updated.snapshot.questions.push(multiplanQuestion({ id: 'manual-question', source: 'manual', ruleId: null }))
    vi.mocked(multiplanApi.show).mockResolvedValueOnce(updated)
    const saving = store.ask(pr.id, questionDraft())
    expect(useBackgroundTasksStore().tasks.length).toBeGreaterThan(0)
    expect(await saving).toBe(true)
    expect(multiplanApi.ask).toHaveBeenCalledOnce()
    expect(multiplanApi.ask).toHaveBeenCalledWith({ ...questionDraft(), multiplanId: saved.snapshot.multiplan.id,
      prId: pr.id, expectedRevision: saved.snapshot.multiplan.revision })
    expect(store.analysis?.snapshot.questions).toHaveLength(2)
    expect(store.analysis?.snapshot.multiplan.revision).toBe(updated.snapshot.multiplan.revision)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('serializes question creation and reports a stale refusal only through Message centre', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.prs.length).toBeGreaterThan(0)
    let refuse!: (reason: unknown) => void
    vi.mocked(multiplanApi.ask).mockReturnValueOnce(new Promise((_, reject) => { refuse = reject }))
    const saving = store.ask(saved.snapshot.prs[0]!.id, questionDraft())
    expect(store.pending).toBe(true)
    expect(useBackgroundTasksStore().tasks.length).toBeGreaterThan(0)
    expect(await store.ask(saved.snapshot.prs[0]!.id, questionDraft())).toBe(false)
    expect(multiplanApi.ask).toHaveBeenCalledOnce()
    refuse(new Error('stale question revision'))
    expect(await saving).toBe(false)
    expect(store.analysis).toBe(saved)
    expect(store.pending).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toBe('stale question revision')
  })

  it('refuses question creation for a PR outside the displayed snapshot', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    expect(store.analysis!.snapshot.prs.length).toBeGreaterThan(0)
    expect(await store.ask('unknown-pr', questionDraft())).toBe(false)
    expect(multiplanApi.ask).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it.each(['accept', 'dismiss'] as const)('resolves a suggestion with %s using its exact revision and question hash', async resolution => {
    const fixture = multiplanAnalysis()
    fixture.snapshot.multiplan.agentQuestionsEnabled = true
    fixture.snapshot.questions = [multiplanQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    vi.mocked(multiplanApi.show).mockResolvedValueOnce(fixture)
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.questions).toHaveLength(1)
    const question = saved.snapshot.questions[0]!
    const updated = structuredClone(fixture)
    updated.snapshot.multiplan.revision++
    updated.snapshot.questions[0]!.state = resolution === 'accept' ? 'open' : 'withdrawn'
    vi.mocked(multiplanApi.show).mockResolvedValueOnce(updated)
    expect(await store.resolveSuggestion(question.prId!, question.id, resolution)).toBe(true)
    expect(multiplanApi.resolveSuggestion).toHaveBeenCalledOnce()
    expect(multiplanApi.resolveSuggestion).toHaveBeenCalledWith({ resolution, transition: {
      multiplanId: saved.snapshot.multiplan.id, prId: question.prId, questionId: question.id,
      expectedRevision: saved.snapshot.multiplan.revision, expectedQuestionHash: question.contentHash,
    } })
    const questions = store.analysis!.snapshot.questions
    expect(questions).toHaveLength(1)
    expect(questions[0]!.state).toBe(resolution === 'accept' ? 'open' : 'withdrawn')
    expect(questions.filter(item => item.state === 'open')).toHaveLength(resolution === 'accept' ? 1 : 0)
    expect(store.analysis?.snapshot.multiplan.revision).toBe(updated.snapshot.multiplan.revision)
  })

  it('preserves a suggestion on refusal and prevents duplicate decisions while pending', async () => {
    const fixture = multiplanAnalysis()
    fixture.snapshot.questions = [multiplanQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    vi.mocked(multiplanApi.show).mockResolvedValueOnce(fixture)
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.questions).toHaveLength(1)
    const question = saved.snapshot.questions[0]!
    let refuse!: (reason: unknown) => void
    vi.mocked(multiplanApi.resolveSuggestion).mockReturnValueOnce(new Promise((_, reject) => { refuse = reject }))
    const saving = store.resolveSuggestion(question.prId!, question.id, 'accept')
    expect(store.pending).toBe(true)
    expect(useBackgroundTasksStore().tasks.length).toBeGreaterThan(0)
    expect(await store.resolveSuggestion(question.prId!, question.id, 'dismiss')).toBe(false)
    expect(multiplanApi.resolveSuggestion).toHaveBeenCalledOnce()
    refuse(new Error('stale suggestion hash'))
    expect(await saving).toBe(false)
    expect(store.analysis).toBe(saved)
    expect(saved.snapshot.questions[0]!.state).toBe('suggested')
    expect(store.pending).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toBe('stale suggestion hash')
  })

  it('refuses non-suggestions and questions owned by another PR without calling IPC', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const snapshot = store.analysis!.snapshot
    expect(snapshot.questions).toHaveLength(1)
    expect(snapshot.prs.length).toBeGreaterThan(0)
    const question = snapshot.questions[0]!
    expect(await store.resolveSuggestion(question.prId!, question.id, 'accept')).toBe(false)
    question.source = 'agent'
    question.state = 'suggested'
    question.prId = 'different-pr'
    expect(await store.resolveSuggestion(snapshot.prs[0]!.id, question.id, 'accept')).toBe(false)
    expect(multiplanApi.resolveSuggestion).not.toHaveBeenCalled()
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
  })

  it('ranks Do next by the opened PR as the current work context', async () => {
    vi.mocked(multiplanApi.show).mockImplementation(async (_id, currentPrId) => contextAnalysis(currentPrId))
    const store = useMultiplanStore()
    expect(await store.initialize()).toBe(true)
    const id = store.analysis!.snapshot.multiplan.id
    expect(multiplanApi.show).toHaveBeenLastCalledWith(id, null)
    expect(store.analysis!.next.length).toBeGreaterThan(2)
    expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS.none)
    store.openPr('pr-1')
    await vi.waitFor(() => expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS['pr-1']))
    expect(multiplanApi.show).toHaveBeenLastCalledWith(id, 'pr-1')
    store.openPr('pr-2')
    await vi.waitFor(() => expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS['pr-2']))
    vi.mocked(multiplanApi.markRead).mockResolvedValueOnce(contextAnalysis(null))
    expect(await store.markRead('pr-2')).toBe(true)
    expect(multiplanApi.show).toHaveBeenLastCalledWith(id, 'pr-2')
    expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS['pr-2'])
    store.closePr()
    await vi.waitFor(() => expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS.none))
    expect(multiplanApi.show).toHaveBeenLastCalledWith(id, null)
    expect(multiplanApi.nearby).toHaveBeenCalledOnce()
  })

  it('serializes decisions and submits exact PR hash and revision for approval', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    const pr = saved.snapshot.prs[0]!
    const response = deferred<MultiplanApprovalReceipt>()
    vi.mocked(multiplanApi.approve).mockReturnValue(response.promise)
    const approving = store.approve(pr.id)
    expect(store.pending).toBe(true)
    expect(await store.markRead(pr.id)).toBe(false)
    expect(multiplanApi.markRead).not.toHaveBeenCalled()
    expect(multiplanApi.approve).toHaveBeenCalledWith(saved.snapshot.multiplan.id, pr.key, saved.snapshot.multiplan.revision, pr.contentHash)
    response.resolve({ approval: { prId: pr.id }, multiplanRevision: saved.snapshot.multiplan.revision + 1 } as unknown as MultiplanApprovalReceipt)
    expect(await approving).toBe(true)
    expect(store.pending).toBe(false)
  })

  it('marks only the explicitly selected content revision read', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    const pr = saved.snapshot.prs[0]!
    vi.mocked(multiplanApi.markRead).mockResolvedValue(saved)
    expect(await store.markRead(pr.id)).toBe(true)
    expect(multiplanApi.markRead).toHaveBeenCalledWith(saved.snapshot.multiplan.id, pr.id, saved.snapshot.multiplan.revision, pr.contentHash)
  })

  it('keeps a stale approval refusal in Message centre without changing content', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    vi.mocked(multiplanApi.approve).mockRejectedValueOnce(new Error('stale revision'))
    expect(await store.approve(saved.snapshot.prs[0]!.id)).toBe(false)
    expect(store.analysis).toBe(saved)
    expect(store.pending).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'stale revision')).toBe(true)
  })

  it('saves the build window at the displayed multiplan revision', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const saved = store.analysis!
    const window = { multiplanId: saved.snapshot.multiplan.id, zone: 'Europe/Berlin', localStart: '23:00',
      localEnd: null, days: [0, 1, 2, 3, 4], enabled: true }
    vi.mocked(multiplanApi.window).mockResolvedValue(saved)
    expect(await store.saveWindow(window)).toBe(true)
    expect(multiplanApi.window).toHaveBeenCalledWith(window.multiplanId, window, saved.snapshot.multiplan.revision)
  })

  it('reports blocking cycles through Message centre while keeping the board usable', async () => {
    const fixture = multiplanAnalysis()
    fixture.graph.blockingCycle = { edgeIds: ['edge-cycle'] }
    vi.mocked(multiplanApi.show).mockResolvedValueOnce(fixture)
    const store = useMultiplanStore()
    expect(await store.initialize()).toBe(true)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(item => item.detail === 'edge-cycle')).toBe(true)
  })

  it('selects a newly created multiplan from the first-run empty state', async () => {
    const store = useMultiplanStore()
    vi.mocked(multiplanApi.list).mockResolvedValueOnce([])
    await store.initialize()
    expect(store.loaded).toBe(true)
    expect(store.multiplans).toHaveLength(0)
    const created = multiplanAnalysis()
    vi.mocked(multiplanApi.create).mockResolvedValueOnce(created)
    expect(await store.create(' Multiplan ')).toBe(true)
    expect(multiplanApi.create).toHaveBeenCalledWith('Multiplan')
    expect(store.multiplans.length).toBeGreaterThan(0)
    expect(store.selectedId).toBe(created.snapshot.multiplan.id)
  })

  it('ignores a multiplan list started before creation completed', async () => {
    const store = useMultiplanStore()
    const listing = deferred<MultiplanAnalysis['snapshot']['multiplan'][]>()
    vi.mocked(multiplanApi.list).mockReturnValueOnce(listing.promise)
    const loading = store.initialize()
    const created = multiplanAnalysis()
    vi.mocked(multiplanApi.create).mockResolvedValueOnce(created)
    expect(await store.create('New multiplan')).toBe(true)
    listing.resolve([])
    expect(await loading).toBe(false)
    expect(store.multiplans.length).toBeGreaterThan(0)
    expect(store.selectedId).toBe(created.snapshot.multiplan.id)
    expect(store.analysis?.snapshot.multiplan.id).toBe(created.snapshot.multiplan.id)
    expect(store.listing).toBe(false)
  })

  it('imports a selected stack through IPC without inventing a frontend plan', async () => {
    const store = useMultiplanStore()
    const created = multiplanAnalysis()
    vi.mocked(multiplanApi.createFromStack).mockResolvedValueOnce(created)
    expect(await store.create('Stack multiplan', { repositoryPath: '/repository', stackId: 'stack-1' })).toBe(true)
    expect(multiplanApi.createFromStack).toHaveBeenCalledWith('Stack multiplan', '/repository', 'stack-1')
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    expect(store.analysis?.snapshot.prs).toEqual(created.snapshot.prs)
  })

  it('selects the new multiplan when an older empty list returns before creation', async () => {
    const store = useMultiplanStore()
    const listing = deferred<MultiplanAnalysis['snapshot']['multiplan'][]>()
    const creating = deferred<MultiplanAnalysis>()
    vi.mocked(multiplanApi.list).mockReturnValueOnce(listing.promise)
    vi.mocked(multiplanApi.create).mockReturnValueOnce(creating.promise)
    const loading = store.initialize()
    const saving = store.create('New multiplan')
    listing.resolve([])
    expect(await loading).toBe(false)
    const created = multiplanAnalysis()
    creating.resolve(created)
    expect(await saving).toBe(true)
    expect(store.selectedId).toBe(created.snapshot.multiplan.id)
    expect(store.analysis?.snapshot.multiplan.id).toBe(created.snapshot.multiplan.id)
    expect(store.multiplans.length).toBeGreaterThan(0)
  })

  it('adds a nearby identity at the current revision and opens the returned PR', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const identity = { providerAccountId: 'account', repositoryRemoteId: 'remote', remotePullRequestId: 'remote-pr' }
    const updated = multiplanAnalysis()
    const added = { ...updated.snapshot.prs[0]!, id: 'pr-2', source: { kind: 'provider' as const, identity } }
    updated.snapshot.prs.push(added)
    updated.snapshot.multiplan.revision++
    vi.mocked(multiplanApi.addProvider).mockResolvedValueOnce(updated)
    expect(await store.addProvider(identity)).toBe(true)
    expect(multiplanApi.addProvider).toHaveBeenCalledWith(updated.snapshot.multiplan.id, identity, updated.snapshot.multiplan.revision - 1)
    expect(store.selectedPrId).toBe(added.id)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(1)
    expect(store.nearby).toHaveLength(0)
  })

  it('restarts nearby discovery that a mutation superseded', async () => {
    const store = useMultiplanStore()
    const superseded = deferred<MultiplanPr[]>()
    const candidate = multiplanPr({ id: 'nearby-pr' })
    vi.mocked(multiplanApi.nearby).mockReturnValueOnce(superseded.promise).mockResolvedValueOnce([candidate])
    const loading = store.initialize()
    await vi.waitFor(() => expect(multiplanApi.nearby).toHaveBeenCalledOnce())
    expect(store.nearbyLoading).toBe(true)
    const saved = store.analysis!
    vi.mocked(multiplanApi.markRead).mockResolvedValue(saved)
    expect(await store.markRead(saved.snapshot.prs[0]!.id)).toBe(true)
    superseded.resolve([])
    await loading
    await vi.waitFor(() => expect(store.nearbyLoaded).toBe(true))
    expect(multiplanApi.nearby).toHaveBeenCalledTimes(2)
    expect(store.nearby.length).toBeGreaterThan(0)
    expect(store.nearby.map(pr => pr.id)).toEqual([candidate.id])
    expect(store.nearbyLoading).toBe(false)
  })

  it('keeps the multiplan board when nearby discovery fails', async () => {
    const store = useMultiplanStore()
    vi.mocked(multiplanApi.nearby).mockRejectedValueOnce(new Error('cache unavailable'))
    expect(await store.initialize()).toBe(true)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(item => item.text === 'cache unavailable')).toBe(true)
    expect(store.nearbyLoading).toBe(false)
    expect(store.nearbyLoaded).toBe(false)
  })

  it('adds selected identities sequentially at advancing revisions inside one job and refreshes nearby once', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    vi.mocked(multiplanApi.nearby).mockClear()
    const begin = vi.spyOn(useBackgroundTasksStore(), 'begin')
    const identities = ['one', 'two'].map(providerIdentity)
    const first = withProviderPrs(identities.slice(0, 1), 2)
    const second = withProviderPrs(identities, 3)
    vi.mocked(multiplanApi.addProvider).mockResolvedValueOnce(first).mockResolvedValueOnce(second)
    expect(await store.addProviders(identities)).toBe(true)
    expect(multiplanApi.addProvider).toHaveBeenCalledTimes(identities.length)
    expect(vi.mocked(multiplanApi.addProvider).mock.calls.map(call => call[1])).toEqual(identities)
    expect(vi.mocked(multiplanApi.addProvider).mock.calls.map(call => call[2])).toEqual([1, 2])
    expect(multiplanApi.nearby).toHaveBeenCalledOnce()
    const saveJobs = begin.mock.calls.map(call => call[0].subject).filter(subject => subject !== MULTIPLAN_COPY.nearby)
    expect(saveJobs).toEqual([MULTIPLAN_COPY.bulkAdd])
    expect(store.analysis?.snapshot.multiplan.revision).toBe(3)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('stops bulk add at the first failure and reports it through the message centre', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const identities = ['one', 'two', 'three'].map(providerIdentity)
    vi.mocked(multiplanApi.addProvider).mockRejectedValueOnce(new Error('provider refused'))
    expect(await store.addProviders(identities)).toBe(false)
    expect(multiplanApi.addProvider).toHaveBeenCalledOnce()
    expect(useMessagesStore().items.some(item => item.text === 'provider refused')).toBe(true)
    expect(store.analysis?.snapshot.multiplan.revision).toBe(1)
  })

  it('keeps the PRs added before a later bulk add failure and reports that failure', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const identities = ['one', 'two', 'three'].map(providerIdentity)
    vi.mocked(multiplanApi.addProvider).mockResolvedValueOnce(withProviderPrs(identities.slice(0, 1), 2))
      .mockRejectedValueOnce(new Error('second refused'))
    expect(await store.addProviders(identities)).toBe(false)
    expect(multiplanApi.addProvider).toHaveBeenCalledTimes(2)
    expect(store.analysis?.snapshot.multiplan.revision).toBe(2)
    const sources = store.analysis?.snapshot.prs.map(pr => pr.source) ?? []
    expect(sources).toContainEqual({ kind: 'provider', identity: identities[0] })
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toBe('second refused')
  })

  it('reports a bulk add refused while another save is pending without calling the provider', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const save = deferred<MultiplanAnalysis>()
    vi.mocked(multiplanApi.addProvider).mockReturnValueOnce(save.promise)
    const running = store.addProvider(providerIdentity('first'))
    expect(store.pending).toBe(true)
    expect(await store.addProviders(['two'].map(providerIdentity))).toBe(false)
    expect(multiplanApi.addProvider).toHaveBeenCalledOnce()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toBe(MULTIPLAN_COPY.bulkAddRefused)
    save.resolve(withProviderPrs([providerIdentity('first')], 2))
    expect(await running).toBe(true)
  })

  it('reports a bulk add whose snapshot lacks a requested PR as invalid', async () => {
    const store = useMultiplanStore()
    await store.initialize()
    const identities = ['one', 'two'].map(providerIdentity)
    vi.mocked(multiplanApi.addProvider).mockResolvedValueOnce(withProviderPrs(identities.slice(0, 1), 2))
      .mockResolvedValueOnce(withProviderPrs(identities.slice(0, 1), 3))
    expect(await store.addProviders(identities)).toBe(false)
    expect(multiplanApi.addProvider).toHaveBeenCalledTimes(2)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toBe(MULTIPLAN_COPY.invalidSnapshot)
  })

  it('persists the guidance dismissal and restores it in a new store', () => {
    localStorage.clear()
    const store = useMultiplanStore()
    expect(store.guideDismissed).toBe(false)
    store.setGuideDismissed(true)
    setActivePinia(createPinia())
    expect(useMultiplanStore().guideDismissed).toBe(true)
    localStorage.clear()
  })
})
