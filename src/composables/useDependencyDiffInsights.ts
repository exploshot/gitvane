import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'
import * as api from '@/api/dependencyInsights'
import { useDependencyPopover } from '@/composables/useDependencyPopover'
import {
  DEPENDENCY_GENERATION_INITIAL, DEPENDENCY_GENERATION_STEP, DEPENDENCY_INTEGRATION_COPY as COPY, DEPENDENCY_SOURCE_FILES,
} from '@/constants/dependencyInsights'
import { corpusSyncRefusalStatus, sameDependencyIdentity, useDependencyInsightsStore } from '@/stores/dependencyInsights'
import type { DependencyViewStatus } from '@/stores/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'
import type { DependencyAnalysisScope, DependencyIdentity, DependencyInsight, DependencyInsightReport, DiffHunk, DiffLine } from '@/types/generated/bindings'

export interface DependencyDiffContext {
  repoPath: string | null
  reviewTabId: string | null
  headRevision: string | null
  baseRevision: string | null
  path: string
  hunks: readonly DiffHunk[]
  expandedLines?: readonly DiffLine[]
  surface: 'pr' | 'history'
}

export function useDependencyDiffInsights(input: Readonly<Ref<DependencyDiffContext>>, preserveSelectionOnDispose: () => boolean = () => false) {
  const selectionId = crypto.randomUUID()
  const settings = useSettingsStore()
  const store = useDependencyInsightsStore()
  store.startCorpusEvents()
  const report = shallowRef<DependencyInsightReport | null>(null)
  const repository = shallowRef<api.DependencyRepositoryTarget | null>(null)
  const status = ref<DependencyViewStatus>('absent')
  const message = ref<string | null>(null)
  const detailsOpen = ref(false)
  const returnFocusTo = shallowRef<HTMLElement | null>(null)
  let selectionGeneration: number | null = null
  let generation = DEPENDENCY_GENERATION_INITIAL
  let observedCorpusSyncGeneration = store.corpusSyncGeneration
  const eligible = computed(() => DEPENDENCY_SOURCE_FILES.some(name => input.value.path === name || input.value.path.endsWith(`/${name}`)))
  const scope = computed<DependencyAnalysisScope | null>(() => input.value.headRevision === null ? null : {
    selectionId, generation: DEPENDENCY_GENERATION_STEP,
    headRevision: input.value.headRevision, baseRevision: input.value.baseRevision,
    ecosystems: [...settings.settings.dependencyInsights.enabledEcosystems],
  })
  const onlineEnabled = computed(() => settings.loaded && !settings.busy
    && !settings.settings.dependencyInsights.offlineOnly && settings.settings.dependencyInsights.onlineScanEnabled)
  const contextKey = computed(() => JSON.stringify([
    input.value.repoPath, input.value.reviewTabId, scope.value, input.value.path, input.value.surface,
    onlineEnabled.value,
  ]))
  function selectedInsight(identity: DependencyIdentity, version: string | null): DependencyInsight | null {
    if (report.value === null) return null
    let selected: DependencyInsight | null = null
    for (const insight of report.value.insights) {
      if (!sameDependencyIdentity(insight.identity, identity) || (insight.resolved?.version ?? null) !== version) continue
      if (selected !== null) return null
      selected = insight
    }
    if (selected === null) return null
    return {
      ...selected,
      status: corpusSyncRefusalStatus(store.corpusSyncOutcome) !== null ? 'failed' : report.value.truncated ? 'unknown' : selected.status,
    }
  }
  const popover = useDependencyPopover(contextKey, async (identity, version) => {
    const selected = selectedInsight(identity, version)
    if (selected === null) {
      throw new api.DependencyInsightsApiError({ code: 'validation', message: COPY.repositoryUnavailable })
    }
    return selected
  })
  async function analyze(online = false, preserveDetails = false): Promise<void> {
    if (online && report.value === null) {
      const context = contextKey.value
      await analyze(false, preserveDetails)
      if (report.value === null || context !== contextKey.value) return
    }
    const visible = new Map<string, { identity: DependencyIdentity; version: string | null }>()
    if (online) {
      for (const decoration of [...(mapped.value.decorations?.values() ?? [])].flat()) {
        const selector = { identity: decoration.identity, version: decoration.version }
        visible.set(JSON.stringify(selector), selector)
      }
    }
    const token = generation + DEPENDENCY_GENERATION_STEP
    generation = token
    const current = () => token === generation
    popover.dismiss()
    if (!preserveDetails) closeDetails()
    report.value = null
    message.value = null
    repository.value = null
    if (!eligible.value) { status.value = 'absent'; return }
    status.value = 'loading'
    const selectedScope = scope.value === null ? null : { ...scope.value, generation: token }
    const result = await store.analyzeDiff({ ...input.value, scope: selectedScope, online,
      onlineEnabled: onlineEnabled.value, visible: [...visible.values()], current })
    if (result === null) return
    repository.value = result.target
    report.value = result.report
    message.value = result.message
    status.value = result.status
  }
  const mapped = shallowRef(store.mapDiff(report.value, input.value))
  watch([report, input, () => store.corpusSyncOutcome], () => {
    mapped.value = store.mapDiff(report.value, input.value)
  }, { deep: true })
  const summary = computed(() => {
    const own = (report.value?.insights ?? []).filter(insight =>
      insight.identity.manifestPath === input.value.path || insight.resolved?.lockfilePath === input.value.path)
    return { dependencies: own.length, advisories: own.reduce((total, insight) => total + insight.findings.length, 0) }
  })
  async function openDetails(identity: DependencyIdentity): Promise<boolean> {
    const repositoryTarget = repository.value
    const selectedScope = scope.value
    const popoverTarget = popover.target.value
    if (popoverTarget === null || !sameDependencyIdentity(popoverTarget.identity, identity)) return false
    const selected = selectedInsight(identity, popoverTarget.version)
    if (repositoryTarget === null || selectedScope === null || selected === null) return false
    returnFocusTo.value = popover.target.value?.anchor ?? null
    detailsOpen.value = true
    popover.dismiss()
    const pending = store.select({ target: repositoryTarget, scope: selectedScope, identity, version: selected.resolved?.version ?? null }, selected)
    const selectedGeneration = store.requestGeneration
    selectionGeneration = selectedGeneration
    await pending
    return detailsOpen.value && selectedGeneration === store.requestGeneration
  }
  function closeDetails(): void {
    const anchor = detailsOpen.value && selectionGeneration === store.requestGeneration ? returnFocusTo.value : null
    returnFocusTo.value = null
    if (detailsOpen.value && selectionGeneration === store.requestGeneration) store.clearSelection()
    selectionGeneration = null
    detailsOpen.value = false
    if (anchor?.isConnected) anchor.focus({ preventScroll: true })
  }
  watch(() => store.requestGeneration, () => {
    if (selectionGeneration !== null && selectionGeneration !== store.requestGeneration) {
      selectionGeneration = null
      detailsOpen.value = false
      returnFocusTo.value = null
    }
  })
  watch(contextKey, () => { closeDetails(); void analyze(onlineEnabled.value) }, { immediate: true, flush: 'sync' })
  watch(() => store.corpusSyncGeneration, () => {
    if (!eligible.value) { observedCorpusSyncGeneration = store.corpusSyncGeneration; return }
    if (observedCorpusSyncGeneration === store.corpusSyncGeneration) return
    observedCorpusSyncGeneration = store.corpusSyncGeneration
    const online = onlineEnabled.value
    void analyze(online, true)
    if (detailsOpen.value && store.selection !== null) void store.analyze(online)
  })
  onScopeDispose(() => { generation += DEPENDENCY_GENERATION_STEP; if (!preserveSelectionOnDispose()) closeDetails() })
  return { eligible, status, message, report, mapped, summary, popover, contextKey, onlineEnabled, analyze, openDetails, closeDetails, detailsOpen, returnFocusTo }
}
