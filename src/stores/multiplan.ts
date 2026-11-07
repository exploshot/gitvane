import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { multiplanApi } from '@/api/multiplan'
import type { MultiplanQuestionDraft } from '@/api/multiplan'
import { MULTIPLAN_COPY as copy, MULTIPLAN_GUIDE, MULTIPLAN_GUIDE_STORAGE_KEY } from '@/constants/multiplan'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'
import { readStoredJson, writeStoredJson } from '@/utils/storedJson'
import type { Multiplan, MultiplanAnalysis, MultiplanBuildWindow, MultiplanPr, MultiplanSuggestionResolution, ProviderPrIdentity } from '@/types/generated/bindings'

export const useMultiplanStore = defineStore('multiplan', () => {
  const multiplans = ref<Multiplan[]>([])
  const analysis = ref<MultiplanAnalysis | null>(null)
  const selectedId = ref<string | null>(null)
  const selectedPrId = ref<string | null>(null)
  const loading = ref(false)
  const listing = ref(false)
  const pending = ref(false)
  const loaded = ref(false)
  const nearby = ref<MultiplanPr[]>([])
  const nearbyLoading = ref(false)
  const nearbyLoaded = ref(false)
  const searchQuery = ref('')
  const guideDismissed = ref(readStoredJson(MULTIPLAN_GUIDE_STORAGE_KEY, (value): value is boolean => typeof value === 'boolean') === true)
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

  function setGuideDismissed(dismissed: boolean): void {
    guideDismissed.value = dismissed
    if (!writeStoredJson(MULTIPLAN_GUIDE_STORAGE_KEY, dismissed)) tasks.recordFailure({ kind: 'component-progress',
      subject: MULTIPLAN_GUIDE.persistenceFailed, identityKey: MULTIPLAN_GUIDE_STORAGE_KEY },
    MULTIPLAN_GUIDE.persistenceFailed, null, true)
  }

  function report(reason: unknown, operation: string = copy.failed): void {
    const subject = JSON.stringify(['multiplan', selectedId.value, operation])
    messages.add({ key: subject, identity: { kind: 'message', subject }, severity: 'error',
      source: copy.title, text: errorMessage(reason, operation) }, { replace: true })
  }

  function accept(value: MultiplanAnalysis): void {
    if (value.snapshot.multiplan.id !== selectedId.value) throw new Error(copy.invalidSnapshot)
    if (analysis.value !== null && value.snapshot.multiplan.revision < analysis.value.snapshot.multiplan.revision) return
    analysis.value = value
    multiplans.value = multiplans.value.map(item => item.id === value.snapshot.multiplan.id ? value.snapshot.multiplan : item)
    if (selectedPrId.value !== null && !value.snapshot.prs.some(pr => pr.id === selectedPrId.value)) selectedPrId.value = null
    const cycleSubject = JSON.stringify(['multiplan-cycle', selectedId.value])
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
      const value = await multiplanApi.show(id, selectedPrId.value)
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
      const candidates = await multiplanApi.nearby(id)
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
    if (id !== null && !multiplans.value.some(item => item.id === id)) {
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
    searchQuery.value = ''
    loading.value = false
    return id === null ? true : load()
  }

  async function initialize(): Promise<boolean> {
    if (pending.value) return false
    const request = ++listVersion
    const task = tasks.begin({ kind: 'component-progress', subject: copy.loading, identityKey: 'multiplan-list' })
    listing.value = true
    try {
      const listed = await multiplanApi.list()
      if (request !== listVersion) return false
      multiplans.value = listed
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

  async function ranked(value: MultiplanAnalysis): Promise<MultiplanAnalysis> {
    return selectedPrId.value === null ? value : multiplanApi.show(value.snapshot.multiplan.id, selectedPrId.value)
  }

  async function mutate(run: (value: MultiplanAnalysis) => Promise<MultiplanAnalysis>, subject: string = copy.saving): Promise<boolean> {
    const value = analysis.value
    if (value === null || pending.value) return false
    const selection = selectionVersion
    const discovering = nearbyLoading.value
    ++loadVersion
    ++nearbyVersion
    nearbyLoading.value = false
    loading.value = false
    pending.value = true
    const task = tasks.begin({ kind: 'component-progress', subject, identityKey: value.snapshot.multiplan.id })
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

  function requirePr(value: MultiplanAnalysis, id: string): MultiplanPr {
    const pr = value.snapshot.prs.find(item => item.id === id)
    if (pr === undefined) throw new Error(copy.invalidSelection)
    return pr
  }

  async function answer(prId: string, questionId: string, optionId: string, note: string | null): Promise<boolean> {
    return mutate(async value => {
      requirePr(value, prId)
      const question = value.snapshot.questions.find(item => item.id === questionId && item.prId === prId)
      if (question === undefined) throw new Error(copy.invalidQuestion)
      await multiplanApi.answer({ multiplanId: value.snapshot.multiplan.id, prId, questionId, optionId, note,
        expectedRevision: value.snapshot.multiplan.revision, expectedQuestionHash: question.contentHash })
      return multiplanApi.show(value.snapshot.multiplan.id, selectedPrId.value)
    })
  }

  function ask(prId: string, draft: MultiplanQuestionDraft): Promise<boolean> {
    return mutate(async value => {
      requirePr(value, prId)
      await multiplanApi.ask({ ...draft, multiplanId: value.snapshot.multiplan.id, prId,
        expectedRevision: value.snapshot.multiplan.revision })
      return multiplanApi.show(value.snapshot.multiplan.id, selectedPrId.value)
    })
  }

  function resolveSuggestion(prId: string, questionId: string, resolution: MultiplanSuggestionResolution): Promise<boolean> {
    return mutate(async value => {
      requirePr(value, prId)
      const question = value.snapshot.questions.find(item => item.id === questionId && item.prId === prId)
      if (question === undefined || question.source !== 'agent' || question.state !== 'suggested') throw new Error(copy.invalidQuestion)
      await multiplanApi.resolveSuggestion({ resolution, transition: {
        multiplanId: value.snapshot.multiplan.id, prId, questionId,
        expectedRevision: value.snapshot.multiplan.revision, expectedQuestionHash: question.contentHash,
      } })
      return multiplanApi.show(value.snapshot.multiplan.id, selectedPrId.value)
    })
  }

  function approve(prId: string): Promise<boolean> {
    return mutate(async value => {
      const pr = requirePr(value, prId)
      await multiplanApi.approve(value.snapshot.multiplan.id, pr.key, value.snapshot.multiplan.revision, pr.contentHash)
      return multiplanApi.show(value.snapshot.multiplan.id, selectedPrId.value)
    })
  }

  function markRead(prId: string): Promise<boolean> {
    return mutate(async value => ranked(await multiplanApi.markRead(value.snapshot.multiplan.id, prId,
      value.snapshot.multiplan.revision, requirePr(value, prId).contentHash)))
  }

  function saveWindow(window: MultiplanBuildWindow): Promise<boolean> {
    return mutate(async value => ranked(await multiplanApi.window(value.snapshot.multiplan.id, window, value.snapshot.multiplan.revision)))
  }

  function findProvider(identity: ProviderPrIdentity): MultiplanPr | undefined {
    return analysis.value?.snapshot.prs.find(pr => pr.source.kind === 'provider'
      && pr.source.identity.providerAccountId === identity.providerAccountId
      && pr.source.identity.repositoryRemoteId === identity.repositoryRemoteId
      && pr.source.identity.remotePullRequestId === identity.remotePullRequestId)
  }

  async function addProvider(identity: ProviderPrIdentity): Promise<boolean> {
    const updated = await mutate(value => multiplanApi.addProvider(value.snapshot.multiplan.id, identity, value.snapshot.multiplan.revision))
    if (!updated) return false
    const added = findProvider(identity)
    if (added === undefined) {
      report(new Error(copy.invalidSnapshot))
      return false
    }
    openPr(added.id)
    await loadNearby()
    return true
  }

  async function addProviders(identities: ProviderPrIdentity[]): Promise<boolean> {
    if (identities.length === 0) return false
    if (analysis.value === null || pending.value) {
      report(new Error(copy.bulkAddRefused), copy.bulkAdd)
      return false
    }
    const failures: unknown[] = []
    const updated = await mutate(async value => {
      let current = value
      for (const identity of identities) {
        try {
          current = await multiplanApi.addProvider(current.snapshot.multiplan.id, identity, current.snapshot.multiplan.revision)
        } catch (reason: unknown) {
          if (current === value) throw reason
          failures.push(reason)
          break
        }
      }
      return current
    }, copy.bulkAdd)
    if (updated) await loadNearby()
    if (failures.length > 0) {
      report(failures[0], copy.bulkAdd)
      return false
    }
    if (!updated) return false
    if (identities.some(identity => findProvider(identity) === undefined)) {
      report(new Error(copy.invalidSnapshot), copy.bulkAdd)
      return false
    }
    return true
  }

  async function create(title: string, stack: { repositoryPath: string; stackId: string } | null = null): Promise<boolean> {
    if (pending.value || title.trim().length === 0) return false
    ++listVersion
    listing.value = false
    const selection = selectionVersion
    const task = tasks.begin({ kind: 'component-progress', subject: copy.saving, identityKey: 'multiplan-create' })
    pending.value = true
    try {
      const value = stack === null ? await multiplanApi.create(title.trim())
        : await multiplanApi.createFromStack(title.trim(), stack.repositoryPath, stack.stackId)
      multiplans.value = [...multiplans.value, value.snapshot.multiplan]
      loaded.value = true
      if (selection === selectionVersion) {
        ++selectionVersion
        ++loadVersion
        loading.value = false
        selectedId.value = value.snapshot.multiplan.id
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

  return { multiplans, analysis, selectedId, selectedPrId, selectedPr, previousKey, nextKey, loading, listing,
    pending, loaded, nearby, nearbyLoading, nearbyLoaded, searchQuery, guideDismissed, setGuideDismissed, initialize, select, load, openPr, closePr, answer, ask, resolveSuggestion,
    approve, markRead, saveWindow, create, addProvider, addProviders, report }
})
