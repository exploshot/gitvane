import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { programmeApi } from '@/api/programme'
import type { ProgrammeQuestionDraft } from '@/api/programme'
import { useProgrammeStore } from '@/stores/programme'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { programmeAnalysis, programmePr, programmeQuestion } from '@/tests/support/programmeFixtures'
import type { ProgrammeAnalysis, ProgrammeApprovalReceipt, ProgrammePr } from '@/types/generated/bindings'

vi.mock('@/api/programme', () => ({ programmeApi: {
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

function questionDraft(): ProgrammeQuestionDraft {
  return { prompt: 'Which scope?', options: ['Core', 'All'], recommendedOptionIndex: 1,
    recommendationNote: 'Include the migration', required: false }
}

const CONTEXT_RANKINGS: Record<string, [string, number][]> = {
  none: [['pr-3', 3], ['pr-1', 3], ['pr-2', 3]],
  'pr-1': [['pr-1', 0], ['pr-2', 1], ['pr-3', 2]],
  'pr-2': [['pr-2', 0], ['pr-1', 1], ['pr-3', 3]],
}

function contextAnalysis(currentPrId: string | null): ProgrammeAnalysis {
  const value = programmeAnalysis()
  value.snapshot.prs = [programmePr({ id: 'pr-1', key: 'GV-1', repositoryId: 'repo-1', groupId: 'group-1' }),
    programmePr({ id: 'pr-2', key: 'GV-2', repositoryId: 'repo-2', groupId: 'group-1' }),
    programmePr({ id: 'pr-3', key: 'GV-3', repositoryId: 'repo-1', groupId: 'group-2' })]
  const template = value.next[0]!
  value.next = CONTEXT_RANKINGS[currentPrId ?? 'none']!.map(([prId, contextSwitchCost]) =>
    ({ ...template, prId, key: value.snapshot.prs.find(pr => pr.id === prId)!.key, reason: { ...template.reason, contextSwitchCost } }))
  return value
}

const ranking = (value: ProgrammeAnalysis | null) => value?.next.map(item => [item.prId, item.reason.contextSwitchCost])

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  const fixture = programmeAnalysis()
  vi.mocked(programmeApi.list).mockResolvedValue([fixture.snapshot.programme])
  vi.mocked(programmeApi.show).mockResolvedValue(fixture)
  vi.mocked(programmeApi.nearby).mockResolvedValue([])
})

describe('Programme store', () => {
  it('loads saved unavailable PRs while reporting progress through Background jobs', async () => {
    const store = useProgrammeStore()
    const tasks = useBackgroundTasksStore()
    const response = deferred<ProgrammeAnalysis>()
    const fixture = programmeAnalysis()
    const pr = fixture.snapshot.prs[0]!
    pr.repositoryState = { kind: 'unavailable', reason: 'missing' }
    vi.mocked(programmeApi.show).mockReturnValue(response.promise)
    const loading = store.initialize()
    await vi.waitFor(() => expect(programmeApi.show).toHaveBeenCalledOnce())
    expect(tasks.tasks.length).toBeGreaterThan(0)
    response.resolve(fixture)
    expect(await loading).toBe(true)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    expect(store.analysis?.snapshot.prs[0]?.repositoryState.kind).toBe('unavailable')
    expect(tasks.tasks).toHaveLength(0)
  })

  it('opens and navigates PRs without marking anything read', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const prs = store.analysis!.snapshot.prs
    expect(prs.length).toBeGreaterThan(0)
    store.openPr(prs[0]!.id)
    expect(store.selectedPr?.id).toBe(prs[0]!.id)
    expect(programmeApi.markRead).not.toHaveBeenCalled()
  })

  it('ignores a late response from a previously selected programme', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const late = deferred<ProgrammeAnalysis>()
    const first = programmeAnalysis()
    const second = programmeAnalysis()
    second.snapshot.programme.id = 'programme-2'
    store.programmes.push(second.snapshot.programme)
    vi.mocked(programmeApi.show).mockReturnValueOnce(late.promise).mockResolvedValueOnce(second)
    const loading = store.load()
    expect(await store.select(second.snapshot.programme.id)).toBe(true)
    late.resolve(first)
    expect(await loading).toBe(false)
    expect(store.analysis?.snapshot.programme.id).toBe(second.snapshot.programme.id)
    expect(store.loading).toBe(false)
  })

  it('retains saved content on refresh failure and publishes one message', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis
    vi.mocked(programmeApi.show).mockRejectedValueOnce(new Error('repository unavailable'))
    expect(await store.load()).toBe(false)
    expect(store.analysis).toBe(saved)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.filter(item => item.text === 'repository unavailable')).toHaveLength(1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('answers the displayed revision and exact question hash then reloads backend analysis', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const snapshot = store.analysis!.snapshot
    const question = snapshot.questions[0]!
    expect(snapshot.questions.length).toBeGreaterThan(0)
    expect(question.options.length).toBeGreaterThan(0)
    const updated = programmeAnalysis()
    updated.snapshot.programme.revision++
    vi.mocked(programmeApi.show).mockResolvedValueOnce(updated)
    expect(await store.answer(question.prId!, question.id, question.options[0]!.id, 'decision')).toBe(true)
    expect(programmeApi.answer).toHaveBeenCalledWith({ programmeId: snapshot.programme.id, prId: question.prId,
      questionId: question.id, optionId: question.options[0]!.id, note: 'decision',
      expectedRevision: snapshot.programme.revision, expectedQuestionHash: question.contentHash })
    expect(store.analysis?.snapshot.programme.revision).toBe(updated.snapshot.programme.revision)
  })

  it('rejects an unknown question locally and preserves the saved revision', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis
    expect(saved!.snapshot.prs.length).toBeGreaterThan(0)
    expect(await store.answer(saved!.snapshot.prs[0]!.id, 'missing', 'option', null)).toBe(false)
    expect(programmeApi.answer).not.toHaveBeenCalled()
    expect(store.analysis).toBe(saved)
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
  })

  it('asks for the selected PR at the displayed revision and refreshes the backend question counts', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.prs.length).toBeGreaterThan(0)
    expect(saved.snapshot.questions).toHaveLength(1)
    const pr = saved.snapshot.prs[0]!
    const updated = programmeAnalysis()
    updated.snapshot.programme.revision++
    updated.snapshot.questions.push(programmeQuestion({ id: 'manual-question', source: 'manual', ruleId: null }))
    vi.mocked(programmeApi.show).mockResolvedValueOnce(updated)
    const saving = store.ask(pr.id, questionDraft())
    expect(useBackgroundTasksStore().tasks.length).toBeGreaterThan(0)
    expect(await saving).toBe(true)
    expect(programmeApi.ask).toHaveBeenCalledOnce()
    expect(programmeApi.ask).toHaveBeenCalledWith({ ...questionDraft(), programmeId: saved.snapshot.programme.id,
      prId: pr.id, expectedRevision: saved.snapshot.programme.revision })
    expect(store.analysis?.snapshot.questions).toHaveLength(2)
    expect(store.analysis?.snapshot.programme.revision).toBe(updated.snapshot.programme.revision)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('serializes question creation and reports a stale refusal only through Message centre', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.prs.length).toBeGreaterThan(0)
    let refuse!: (reason: unknown) => void
    vi.mocked(programmeApi.ask).mockReturnValueOnce(new Promise((_, reject) => { refuse = reject }))
    const saving = store.ask(saved.snapshot.prs[0]!.id, questionDraft())
    expect(store.pending).toBe(true)
    expect(useBackgroundTasksStore().tasks.length).toBeGreaterThan(0)
    expect(await store.ask(saved.snapshot.prs[0]!.id, questionDraft())).toBe(false)
    expect(programmeApi.ask).toHaveBeenCalledOnce()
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
    const store = useProgrammeStore()
    await store.initialize()
    expect(store.analysis!.snapshot.prs.length).toBeGreaterThan(0)
    expect(await store.ask('unknown-pr', questionDraft())).toBe(false)
    expect(programmeApi.ask).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it.each(['accept', 'dismiss'] as const)('resolves a suggestion with %s using its exact revision and question hash', async resolution => {
    const fixture = programmeAnalysis()
    fixture.snapshot.programme.agentQuestionsEnabled = true
    fixture.snapshot.questions = [programmeQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    vi.mocked(programmeApi.show).mockResolvedValueOnce(fixture)
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.questions).toHaveLength(1)
    const question = saved.snapshot.questions[0]!
    const updated = structuredClone(fixture)
    updated.snapshot.programme.revision++
    updated.snapshot.questions[0]!.state = resolution === 'accept' ? 'open' : 'withdrawn'
    vi.mocked(programmeApi.show).mockResolvedValueOnce(updated)
    expect(await store.resolveSuggestion(question.prId!, question.id, resolution)).toBe(true)
    expect(programmeApi.resolveSuggestion).toHaveBeenCalledOnce()
    expect(programmeApi.resolveSuggestion).toHaveBeenCalledWith({ resolution, transition: {
      programmeId: saved.snapshot.programme.id, prId: question.prId, questionId: question.id,
      expectedRevision: saved.snapshot.programme.revision, expectedQuestionHash: question.contentHash,
    } })
    const questions = store.analysis!.snapshot.questions
    expect(questions).toHaveLength(1)
    expect(questions[0]!.state).toBe(resolution === 'accept' ? 'open' : 'withdrawn')
    expect(questions.filter(item => item.state === 'open')).toHaveLength(resolution === 'accept' ? 1 : 0)
    expect(store.analysis?.snapshot.programme.revision).toBe(updated.snapshot.programme.revision)
  })

  it('preserves a suggestion on refusal and prevents duplicate decisions while pending', async () => {
    const fixture = programmeAnalysis()
    fixture.snapshot.questions = [programmeQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    vi.mocked(programmeApi.show).mockResolvedValueOnce(fixture)
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    expect(saved.snapshot.questions).toHaveLength(1)
    const question = saved.snapshot.questions[0]!
    let refuse!: (reason: unknown) => void
    vi.mocked(programmeApi.resolveSuggestion).mockReturnValueOnce(new Promise((_, reject) => { refuse = reject }))
    const saving = store.resolveSuggestion(question.prId!, question.id, 'accept')
    expect(store.pending).toBe(true)
    expect(useBackgroundTasksStore().tasks.length).toBeGreaterThan(0)
    expect(await store.resolveSuggestion(question.prId!, question.id, 'dismiss')).toBe(false)
    expect(programmeApi.resolveSuggestion).toHaveBeenCalledOnce()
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
    const store = useProgrammeStore()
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
    expect(programmeApi.resolveSuggestion).not.toHaveBeenCalled()
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
  })

  it('ranks Do next by the opened PR as the current work context', async () => {
    vi.mocked(programmeApi.show).mockImplementation(async (_id, currentPrId) => contextAnalysis(currentPrId))
    const store = useProgrammeStore()
    expect(await store.initialize()).toBe(true)
    const id = store.analysis!.snapshot.programme.id
    expect(programmeApi.show).toHaveBeenLastCalledWith(id, null)
    expect(store.analysis!.next.length).toBeGreaterThan(2)
    expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS.none)
    store.openPr('pr-1')
    await vi.waitFor(() => expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS['pr-1']))
    expect(programmeApi.show).toHaveBeenLastCalledWith(id, 'pr-1')
    store.openPr('pr-2')
    await vi.waitFor(() => expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS['pr-2']))
    vi.mocked(programmeApi.markRead).mockResolvedValueOnce(contextAnalysis(null))
    expect(await store.markRead('pr-2')).toBe(true)
    expect(programmeApi.show).toHaveBeenLastCalledWith(id, 'pr-2')
    expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS['pr-2'])
    store.closePr()
    await vi.waitFor(() => expect(ranking(store.analysis)).toEqual(CONTEXT_RANKINGS.none))
    expect(programmeApi.show).toHaveBeenLastCalledWith(id, null)
    expect(programmeApi.nearby).toHaveBeenCalledOnce()
  })

  it('serializes decisions and submits exact PR hash and revision for approval', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    const pr = saved.snapshot.prs[0]!
    const response = deferred<ProgrammeApprovalReceipt>()
    vi.mocked(programmeApi.approve).mockReturnValue(response.promise)
    const approving = store.approve(pr.id)
    expect(store.pending).toBe(true)
    expect(await store.markRead(pr.id)).toBe(false)
    expect(programmeApi.markRead).not.toHaveBeenCalled()
    expect(programmeApi.approve).toHaveBeenCalledWith(saved.snapshot.programme.id, pr.key, saved.snapshot.programme.revision, pr.contentHash)
    response.resolve({ approval: { prId: pr.id }, programmeRevision: saved.snapshot.programme.revision + 1 } as unknown as ProgrammeApprovalReceipt)
    expect(await approving).toBe(true)
    expect(store.pending).toBe(false)
  })

  it('marks only the explicitly selected content revision read', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    const pr = saved.snapshot.prs[0]!
    vi.mocked(programmeApi.markRead).mockResolvedValue(saved)
    expect(await store.markRead(pr.id)).toBe(true)
    expect(programmeApi.markRead).toHaveBeenCalledWith(saved.snapshot.programme.id, pr.id, saved.snapshot.programme.revision, pr.contentHash)
  })

  it('keeps a stale approval refusal in Message centre without changing content', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    vi.mocked(programmeApi.approve).mockRejectedValueOnce(new Error('stale revision'))
    expect(await store.approve(saved.snapshot.prs[0]!.id)).toBe(false)
    expect(store.analysis).toBe(saved)
    expect(store.pending).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'stale revision')).toBe(true)
  })

  it('saves the build window at the displayed programme revision', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const saved = store.analysis!
    const window = { programmeId: saved.snapshot.programme.id, zone: 'Europe/Berlin', localStart: '23:00',
      localEnd: null, days: [0, 1, 2, 3, 4], enabled: true }
    vi.mocked(programmeApi.window).mockResolvedValue(saved)
    expect(await store.saveWindow(window)).toBe(true)
    expect(programmeApi.window).toHaveBeenCalledWith(window.programmeId, window, saved.snapshot.programme.revision)
  })

  it('reports blocking cycles through Message centre while keeping the board usable', async () => {
    const fixture = programmeAnalysis()
    fixture.graph.blockingCycle = { edgeIds: ['edge-cycle'] }
    vi.mocked(programmeApi.show).mockResolvedValueOnce(fixture)
    const store = useProgrammeStore()
    expect(await store.initialize()).toBe(true)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(item => item.detail === 'edge-cycle')).toBe(true)
  })

  it('selects a newly created programme from the first-run empty state', async () => {
    const store = useProgrammeStore()
    vi.mocked(programmeApi.list).mockResolvedValueOnce([])
    await store.initialize()
    expect(store.loaded).toBe(true)
    expect(store.programmes).toHaveLength(0)
    const created = programmeAnalysis()
    vi.mocked(programmeApi.create).mockResolvedValueOnce(created)
    expect(await store.create(' Programme ')).toBe(true)
    expect(programmeApi.create).toHaveBeenCalledWith('Programme')
    expect(store.programmes.length).toBeGreaterThan(0)
    expect(store.selectedId).toBe(created.snapshot.programme.id)
  })

  it('ignores a programme list started before creation completed', async () => {
    const store = useProgrammeStore()
    const listing = deferred<ProgrammeAnalysis['snapshot']['programme'][]>()
    vi.mocked(programmeApi.list).mockReturnValueOnce(listing.promise)
    const loading = store.initialize()
    const created = programmeAnalysis()
    vi.mocked(programmeApi.create).mockResolvedValueOnce(created)
    expect(await store.create('New programme')).toBe(true)
    listing.resolve([])
    expect(await loading).toBe(false)
    expect(store.programmes.length).toBeGreaterThan(0)
    expect(store.selectedId).toBe(created.snapshot.programme.id)
    expect(store.analysis?.snapshot.programme.id).toBe(created.snapshot.programme.id)
    expect(store.listing).toBe(false)
  })

  it('imports a selected stack through IPC without inventing a frontend plan', async () => {
    const store = useProgrammeStore()
    const created = programmeAnalysis()
    vi.mocked(programmeApi.createFromStack).mockResolvedValueOnce(created)
    expect(await store.create('Stack programme', { repositoryPath: '/repository', stackId: 'stack-1' })).toBe(true)
    expect(programmeApi.createFromStack).toHaveBeenCalledWith('Stack programme', '/repository', 'stack-1')
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    expect(store.analysis?.snapshot.prs).toEqual(created.snapshot.prs)
  })

  it('selects the new programme when an older empty list returns before creation', async () => {
    const store = useProgrammeStore()
    const listing = deferred<ProgrammeAnalysis['snapshot']['programme'][]>()
    const creating = deferred<ProgrammeAnalysis>()
    vi.mocked(programmeApi.list).mockReturnValueOnce(listing.promise)
    vi.mocked(programmeApi.create).mockReturnValueOnce(creating.promise)
    const loading = store.initialize()
    const saving = store.create('New programme')
    listing.resolve([])
    expect(await loading).toBe(false)
    const created = programmeAnalysis()
    creating.resolve(created)
    expect(await saving).toBe(true)
    expect(store.selectedId).toBe(created.snapshot.programme.id)
    expect(store.analysis?.snapshot.programme.id).toBe(created.snapshot.programme.id)
    expect(store.programmes.length).toBeGreaterThan(0)
  })

  it('adds a nearby identity at the current revision and opens the returned PR', async () => {
    const store = useProgrammeStore()
    await store.initialize()
    const identity = { providerAccountId: 'account', repositoryRemoteId: 'remote', remotePullRequestId: 'remote-pr' }
    const updated = programmeAnalysis()
    const added = { ...updated.snapshot.prs[0]!, id: 'pr-2', source: { kind: 'provider' as const, identity } }
    updated.snapshot.prs.push(added)
    updated.snapshot.programme.revision++
    vi.mocked(programmeApi.addProvider).mockResolvedValueOnce(updated)
    expect(await store.addProvider(identity)).toBe(true)
    expect(programmeApi.addProvider).toHaveBeenCalledWith(updated.snapshot.programme.id, identity, updated.snapshot.programme.revision - 1)
    expect(store.selectedPrId).toBe(added.id)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(1)
    expect(store.nearby).toHaveLength(0)
  })

  it('restarts nearby discovery that a mutation superseded', async () => {
    const store = useProgrammeStore()
    const superseded = deferred<ProgrammePr[]>()
    const candidate = programmePr({ id: 'nearby-pr' })
    vi.mocked(programmeApi.nearby).mockReturnValueOnce(superseded.promise).mockResolvedValueOnce([candidate])
    const loading = store.initialize()
    await vi.waitFor(() => expect(programmeApi.nearby).toHaveBeenCalledOnce())
    expect(store.nearbyLoading).toBe(true)
    const saved = store.analysis!
    vi.mocked(programmeApi.markRead).mockResolvedValue(saved)
    expect(await store.markRead(saved.snapshot.prs[0]!.id)).toBe(true)
    superseded.resolve([])
    await loading
    await vi.waitFor(() => expect(store.nearbyLoaded).toBe(true))
    expect(programmeApi.nearby).toHaveBeenCalledTimes(2)
    expect(store.nearby.length).toBeGreaterThan(0)
    expect(store.nearby.map(pr => pr.id)).toEqual([candidate.id])
    expect(store.nearbyLoading).toBe(false)
  })

  it('keeps the programme board when nearby discovery fails', async () => {
    const store = useProgrammeStore()
    vi.mocked(programmeApi.nearby).mockRejectedValueOnce(new Error('cache unavailable'))
    expect(await store.initialize()).toBe(true)
    expect(store.analysis?.snapshot.prs.length).toBeGreaterThan(0)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(item => item.text === 'cache unavailable')).toBe(true)
    expect(store.nearbyLoading).toBe(false)
    expect(store.nearbyLoaded).toBe(false)
  })
})
