import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { programmeApi } from '@/api/programme'
import type { ProgrammeQuestionDraft } from '@/api/programme'
import { PROGRAMME_COPY as copy } from '@/constants/programme'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'
import type { Programme, ProgrammeAnalysis, ProgrammeBuildWindow, ProgrammePr, ProgrammeSuggestionResolution, ProviderPrIdentity } from '@/types/generated/bindings'

export const useProgrammeStore = defineStore('programme', () => {
  const programmes = ref<Programme[]>([])
  const analysis = ref<ProgrammeAnalysis | null>(null)
  const selectedId = ref<string | null>(null)
  const selectedPrId = ref<string | null>(null)
  const loading = ref(false)
  const listing = ref(false)
  const pending = ref(false)
  const loaded = ref(false)
  const nearby = ref<ProgrammePr[]>([])
  const nearbyLoading = ref(false)
  const nearbyLoaded = ref(false)
  let selectionVersion = 0
  let loadVersion = 0
  let listVersion = 0
  let nearbyVersion = 0
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  const selectedPr = computed(() => analysis.value?.snapshot.prs.find(pr => pr.id === selectedPrId.value) ?? null)
  const selectedIndex = computed(() => analysis.value?.snapshot.prs.findIndex(pr => pr.id === selectedPrId.value) ?? -1)
  const previousKey = computed(() => selectedIndex.value > 0 ? analysis.value?.snapshot.prs[selectedIndex.value - 1]?.id ?? null : null)
  const nextKey = computed(() => selectedIndex.value < 0 ? null : analysis.value?.snapshot.prs[selectedIndex.value + 1]?.id ?? null)

  function report(reason: unknown, operation: string = copy.failed): void {
    const subject = JSON.stringify(['programme', selectedId.value, operation])
    messages.add({ key: subject, identity: { kind: 'message', subject }, severity: 'error',
      source: copy.title, text: errorMessage(reason, operation) }, { replace: true })
  }

  function accept(value: ProgrammeAnalysis): void {
    if (value.snapshot.programme.id !== selectedId.value) throw new Error(copy.invalidSnapshot)
    if (analysis.value !== null && value.snapshot.programme.revision < analysis.value.snapshot.programme.revision) return
    analysis.value = value
    programmes.value = programmes.value.map(item => item.id === value.snapshot.programme.id ? value.snapshot.programme : item)
    if (selectedPrId.value !== null && !value.snapshot.prs.some(pr => pr.id === selectedPrId.value)) selectedPrId.value = null
    const cycleSubject = JSON.stringify(['programme-cycle', selectedId.value])
    if (value.graph.blockingCycle !== null) {
      messages.add({ key: cycleSubject, identity: { kind: 'message', subject: cycleSubject },
        severity: 'error', source: copy.title, text: copy.cycle,
        detail: value.graph.blockingCycle.edgeIds.join('\n') }, { replace: true })
    } else messages.dismissIdentity({ kind: 'message', subject: cycleSubject })
  }

  async function load(discover = true): Promise<boolean> {
    const id = selectedId.value
    if (id === null || pending.value) return false
    const selection = selectionVersion
    const request = ++loadVersion
    const current = () => selection === selectionVersion && request === loadVersion
    const task = tasks.begin({ kind: 'component-progress', subject: copy.loading, identityKey: id })
    loading.value = true
    try {
      const value = await programmeApi.show(id, selectedPrId.value)
      if (!current()) return false
      accept(value)
      if (discover) await loadNearby()
      return current()
    } catch (reason: unknown) {
      if (current()) report(reason)
      return false
    } finally {
      tasks.settle(task)
      if (current()) loading.value = false
    }
  }

  async function loadNearby(): Promise<boolean> {
    const id = selectedId.value
    if (id === null) return false
    const selection = selectionVersion
    const request = ++nearbyVersion
    const current = () => selection === selectionVersion && request === nearbyVersion
    const task = tasks.begin({ kind: 'component-progress', subject: copy.nearby, identityKey: id })
    nearbyLoading.value = true
    try {
      const candidates = await programmeApi.nearby(id)
      if (!current()) return false
      nearby.value = candidates
      nearbyLoaded.value = true
      return true
    } catch (reason: unknown) {
      if (current()) report(reason, copy.nearby)
      return false
    } finally {
      tasks.settle(task)
      if (current()) nearbyLoading.value = false
    }
  }

  async function select(id: string | null): Promise<boolean> {
    if (id !== null && !programmes.value.some(item => item.id === id)) {
      report(new Error(copy.invalidSelection))
      return false
    }
    ++selectionVersion
    ++loadVersion
    selectedId.value = id
    selectedPrId.value = null
    analysis.value = null
    nearby.value = []
    nearbyLoaded.value = false
    nearbyLoading.value = false
    loading.value = false
    return id === null ? true : load()
  }

  async function initialize(): Promise<boolean> {
    if (pending.value) return false
    const request = ++listVersion
    const task = tasks.begin({ kind: 'component-progress', subject: copy.loading, identityKey: 'programme-list' })
    listing.value = true
    try {
      const listed = await programmeApi.list()
      if (request !== listVersion) return false
      programmes.value = listed
      loaded.value = true
      if (selectedId.value !== null && listed.some(item => item.id === selectedId.value)) return load()
      return select(listed[0]?.id ?? null)
    } catch (reason: unknown) {
      if (request === listVersion) report(reason)
      return false
    } finally {
      tasks.settle(task)
      if (request === listVersion) listing.value = false
    }
  }

  function openPr(id: string): void {
    if (!analysis.value?.snapshot.prs.some(pr => pr.id === id)) {
      report(new Error(copy.invalidSelection))
      return
    }
    focus(id)
  }

  function closePr(): void {
    focus(null)
  }

  function focus(id: string | null): void {
    if (selectedPrId.value === id) return
    selectedPrId.value = id
    void load(!nearbyLoaded.value && !nearbyLoading.value)
  }

  async function ranked(value: ProgrammeAnalysis): Promise<ProgrammeAnalysis> {
    return selectedPrId.value === null ? value : programmeApi.show(value.snapshot.programme.id, selectedPrId.value)
  }

  async function mutate(run: (value: ProgrammeAnalysis) => Promise<ProgrammeAnalysis>): Promise<boolean> {
    const value = analysis.value
    if (value === null || pending.value) return false
    const selection = selectionVersion
    const discovering = nearbyLoading.value
    ++loadVersion
    ++nearbyVersion
    nearbyLoading.value = false
    loading.value = false
    pending.value = true
    const task = tasks.begin({ kind: 'component-progress', subject: copy.saving, identityKey: value.snapshot.programme.id })
    try {
      const updated = await run(value)
      if (selection !== selectionVersion) return false
      accept(updated)
      return true
    } catch (reason: unknown) {
      report(reason)
      return false
    } finally {
      tasks.settle(task)
      pending.value = false
      if (selection !== selectionVersion && selectedId.value !== null) void load()
      else if (selection === selectionVersion && discovering) void loadNearby()
    }
  }

  function requirePr(value: ProgrammeAnalysis, id: string): ProgrammePr {
    const pr = value.snapshot.prs.find(item => item.id === id)
    if (pr === undefined) throw new Error(copy.invalidSelection)
    return pr
  }

  async function answer(prId: string, questionId: string, optionId: string, note: string | null): Promise<boolean> {
    return mutate(async value => {
      requirePr(value, prId)
      const question = value.snapshot.questions.find(item => item.id === questionId && item.prId === prId)
      if (question === undefined) throw new Error(copy.invalidQuestion)
      await programmeApi.answer({ programmeId: value.snapshot.programme.id, prId, questionId, optionId, note,
        expectedRevision: value.snapshot.programme.revision, expectedQuestionHash: question.contentHash })
      return programmeApi.show(value.snapshot.programme.id, selectedPrId.value)
    })
  }

  function ask(prId: string, draft: ProgrammeQuestionDraft): Promise<boolean> {
    return mutate(async value => {
      requirePr(value, prId)
      await programmeApi.ask({ ...draft, programmeId: value.snapshot.programme.id, prId,
        expectedRevision: value.snapshot.programme.revision })
      return programmeApi.show(value.snapshot.programme.id, selectedPrId.value)
    })
  }

  function resolveSuggestion(prId: string, questionId: string, resolution: ProgrammeSuggestionResolution): Promise<boolean> {
    return mutate(async value => {
      requirePr(value, prId)
      const question = value.snapshot.questions.find(item => item.id === questionId && item.prId === prId)
      if (question === undefined || question.source !== 'agent' || question.state !== 'suggested') throw new Error(copy.invalidQuestion)
      await programmeApi.resolveSuggestion({ resolution, transition: {
        programmeId: value.snapshot.programme.id, prId, questionId,
        expectedRevision: value.snapshot.programme.revision, expectedQuestionHash: question.contentHash,
      } })
      return programmeApi.show(value.snapshot.programme.id, selectedPrId.value)
    })
  }

  function approve(prId: string): Promise<boolean> {
    return mutate(async value => {
      const pr = requirePr(value, prId)
      await programmeApi.approve(value.snapshot.programme.id, pr.key, value.snapshot.programme.revision, pr.contentHash)
      return programmeApi.show(value.snapshot.programme.id, selectedPrId.value)
    })
  }

  function markRead(prId: string): Promise<boolean> {
    return mutate(async value => ranked(await programmeApi.markRead(value.snapshot.programme.id, prId,
      value.snapshot.programme.revision, requirePr(value, prId).contentHash)))
  }

  function saveWindow(window: ProgrammeBuildWindow): Promise<boolean> {
    return mutate(async value => ranked(await programmeApi.window(value.snapshot.programme.id, window, value.snapshot.programme.revision)))
  }

  async function addProvider(identity: ProviderPrIdentity): Promise<boolean> {
    const updated = await mutate(value => programmeApi.addProvider(value.snapshot.programme.id, identity, value.snapshot.programme.revision))
    if (!updated) return false
    const added = analysis.value?.snapshot.prs.find(pr => pr.source.kind === 'provider'
      && pr.source.identity.providerAccountId === identity.providerAccountId
      && pr.source.identity.repositoryRemoteId === identity.repositoryRemoteId
      && pr.source.identity.remotePullRequestId === identity.remotePullRequestId)
    if (added === undefined) {
      report(new Error(copy.invalidSnapshot))
      return false
    }
    openPr(added.id)
    await loadNearby()
    return true
  }

  async function create(title: string, stack: { repositoryPath: string; stackId: string } | null = null): Promise<boolean> {
    if (pending.value || title.trim().length === 0) return false
    ++listVersion
    listing.value = false
    const selection = selectionVersion
    const task = tasks.begin({ kind: 'component-progress', subject: copy.saving, identityKey: 'programme-create' })
    pending.value = true
    try {
      const value = stack === null ? await programmeApi.create(title.trim())
        : await programmeApi.createFromStack(title.trim(), stack.repositoryPath, stack.stackId)
      programmes.value = [...programmes.value, value.snapshot.programme]
      loaded.value = true
      if (selection === selectionVersion) {
        ++selectionVersion
        ++loadVersion
        loading.value = false
        selectedId.value = value.snapshot.programme.id
        selectedPrId.value = null
        analysis.value = null
        nearby.value = []
        nearbyLoaded.value = false
        accept(value)
        await loadNearby()
      }
      return true
    } catch (reason: unknown) {
      report(reason)
      return false
    } finally {
      pending.value = false
      tasks.settle(task)
    }
  }

  return { programmes, analysis, selectedId, selectedPrId, selectedPr, previousKey, nextKey, loading, listing,
    pending, loaded, nearby, nearbyLoading, nearbyLoaded, initialize, select, load, openPr, closePr, answer, ask, resolveSuggestion,
    approve, markRead, saveWindow, create, addProvider, report }
})
