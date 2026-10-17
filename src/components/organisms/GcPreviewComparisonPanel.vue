<script setup lang="ts">
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, nextTick, onUnmounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { authorizePreviewConfiguration, revokePreviewAuthorization, savePreviewProposal } from '@/api/preview'
import {
  PREVIEW_COMPARISON_CONCURRENT_SESSIONS, PREVIEW_COMPARISON_HOST_MEMORY_FRACTION,
  PREVIEW_COMPARISON_ON_DEMAND_SESSIONS, PREVIEW_COMPARISON_VM_MEMORY_BYTES,
  PREVIEW_COMPARISON_WIDTH_PX, PREVIEW_COPY as copy,
} from '@/constants/preview'
import { usePreviewStore } from '@/stores/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { PreviewState } from '@/stores/preview'
import type { PreviewProposalLayer, ResolutionContext } from '@/types/generated/bindings'

const props = defineProps<{
  tabId: string
  repositoryPath: string | null
  pullRequestId: string | null
  baseRevision: string | null
  headRevision: string
  baseChangedPaths?: string[]
  headChangedPaths?: string[]
  changedPathsComplete?: boolean
  selectedPath?: string | null
  baseSelectedPath?: string | null
  baseSelectedSourceAbsent?: boolean
  headSelectedSourceAbsent?: boolean
}>()
const emit = defineEmits<{ close: [] }>()
const store = usePreviewStore()
const backgroundTasks = useBackgroundTasksStore()
const closeButton = ref<InstanceType<typeof GcButton> | null>(null)
const pair = ref({ tabId: props.tabId, repositoryPath: props.repositoryPath,
  pullRequestId: props.pullRequestId, baseRevision: props.baseRevision, headRevision: props.headRevision,
  baseChangedPaths: props.baseChangedPaths ?? [], headChangedPaths: props.headChangedPaths ?? [],
  changedPathsComplete: props.changedPathsComplete })
const baseId = computed(() => `${pair.value.tabId}:preview:before:${pair.value.baseRevision}`)
const headId = computed(() => `${pair.value.tabId}:preview:after:${pair.value.headRevision}`)
const identicalRevisions = computed(() => pair.value.baseRevision !== null
  && pair.value.baseRevision === pair.value.headRevision)
const baseState = computed(() => store.records[baseId.value] ?? null)
const headState = computed(() => store.records[headId.value] ?? null)
function repositoryLost(state: PreviewState | null): boolean {
  return state?.status?.kind === 'unavailable' && state.status.reason === 'repository'
}
const repositoryUnavailable = computed(() => repositoryLost(baseState.value) || repositoryLost(headState.value))
const basePane = ref<InstanceType<typeof GcPreviewPanel> | null>(null)
const headPane = ref<InstanceType<typeof GcPreviewPanel> | null>(null)
const view = ref<'sideBySide' | 'before' | 'after'>('sideBySide')
const comparisonTabs = [
  { id: 'sideBySide', label: copy.sideBySide, dataUi: 'preview.show-both' },
  { id: 'before', label: copy.beforeOnly, dataUi: 'preview.show-before' },
  { id: 'after', label: copy.afterOnly, dataUi: 'preview.show-after' },
] as const
const viewport = ref<'desktop' | 'tablet' | 'mobile'>('desktop')
const route = ref('/')
const copiedFrom = ref<string | null>(null)
const configurationError = ref<string | null>(null)
let repositoryEpoch = 0
const copying = ref(false)
const beforeSessionPending = computed(() => baseState.value?.status?.kind === 'loading'
  || (baseState.value?.sessionLookups ?? 0) > 0)
const beforeSessionBlocked = computed(() => beforeSessionPending.value
  || baseState.value?.status?.kind === 'unavailable' || baseState.value?.status?.kind === 'rejected'
  || baseState.value?.status?.kind === 'conflict' || baseState.value?.error != null)
const confirmingOverwrite = ref(false)
watch(repositoryUnavailable, unavailable => {
  if (!unavailable) return
  ++repositoryEpoch
  copiedFrom.value = null
  configurationError.value = null
  confirmingOverwrite.value = false
}, { flush: 'sync' })
const closing = ref(false)
const stopError = ref(false)
const pendingStops = new Set<string>()
const pendingLookupStops = new Set<string>()
const stale = computed(() => pair.value.tabId !== props.tabId
  || pair.value.repositoryPath !== props.repositoryPath
  || pair.value.pullRequestId !== props.pullRequestId
  || pair.value.baseRevision !== props.baseRevision
  || pair.value.headRevision !== props.headRevision)
backgroundTasks.observeNotices(() => stale.value, value => value ? [{
  kind: 'warning', start: { kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.compare, identityKey: `${props.tabId}:stale-pair` }, message: copy.stalePair,
}] : [])
backgroundTasks.observeNotices(() => stopError.value, value => value ? [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.compare, identityKey: `${props.tabId}:stop` }, message: copy.stopRequired,
  retry: { available: () => !closing.value, run: () => { void retryStop() } },
}] : [])
backgroundTasks.observeNotices(() => configurationError.value, value => value ? [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.compare, identityKey: `${props.tabId}:copy-configuration` }, message: value,
}] : [])
const availableMemory = typeof navigator === 'undefined' ? undefined
  : (navigator as Navigator & { deviceMemory?: number }).deviceMemory
const maxActive = availableMemory !== undefined
  && availableMemory * PREVIEW_COMPARISON_VM_MEMORY_BYTES * PREVIEW_COMPARISON_HOST_MEMORY_FRACTION
    >= PREVIEW_COMPARISON_CONCURRENT_SESSIONS * PREVIEW_COMPARISON_VM_MEMORY_BYTES
  ? PREVIEW_COMPARISON_CONCURRENT_SESSIONS : PREVIEW_COMPARISON_ON_DEMAND_SESSIONS
const onDemand = maxActive === PREVIEW_COMPARISON_ON_DEMAND_SESSIONS

function active(state: typeof baseState.value): boolean {
  const session = state?.status?.kind === 'configured' ? state.status.session : null
  return state?.status?.kind === 'loading' || (state?.sessionLookups ?? 0) > 0
    || state?.starting === true || state?.stopping === true
    || state?.startPendingConfirmation === true || state?.stopPendingConfirmation === true
    || state?.unavailableFromSessionLookup === true || state?.liveGeneration != null || session?.guestRunning === true
    || session?.phase === 'running' || session?.phase === 'ready'
    || session?.phase === 'stopping'
}

function canStart(side: 'base' | 'head'): boolean {
  if (stale.value || closing.value) return false
  if (side === 'base' && copying.value) return false
  if (!onDemand) return true
  return !active(side === 'base' ? headState.value : baseState.value)
}

const configurationMatch = computed(() => {
  if (repositoryUnavailable.value) return null
  const before = baseState.value?.settings?.proposal
  const after = headState.value?.settings?.proposal
  if (before === undefined || after === undefined) return null
  return JSON.stringify(before) === JSON.stringify(after)
})
const copySettingsMatch = computed(() => configurationMatch.value === true
  && JSON.stringify(baseState.value?.settings?.localAuthorization)
    === JSON.stringify(headState.value?.settings?.localAuthorization))
const seedData = computed(() => [baseState.value?.settings?.proposal, headState.value?.settings?.proposal]
  .some(proposal => proposal?.requirements.some(requirement => requirement.seedData))
  && !repositoryUnavailable.value)

async function stopBoth(): Promise<boolean> {
  const sides = identicalRevisions.value
    ? [[headId.value, headState.value] as const]
    : [[baseId.value, baseState.value] as const, [headId.value, headState.value] as const]
  for (const [id, state] of sides) {
    if (pendingLookupStops.has(id) && state?.status?.kind === 'configured' && state.status.session === null
      && state.sessionLookups === 0 && state.error === null && !state.startPendingConfirmation
      && !state.stopPendingConfirmation) {
      pendingLookupStops.delete(id)
      pendingStops.delete(id)
    }
  }
  const targets = sides.filter(([id, state]) => active(state) || pendingStops.has(id))
  const results = await Promise.allSettled(targets.map(([id]) => store.stop(id)))
  results.forEach((result, index) => {
    const target = targets[index]
    if (target === undefined) return
    if (result.status === 'fulfilled' && result.value) {
      pendingStops.delete(target[0])
      pendingLookupStops.delete(target[0])
    } else {
      pendingStops.add(target[0])
      if ((target[1]?.status?.kind === 'loading' || (target[1]?.sessionLookups ?? 0) > 0)
        && target[1]?.startPendingConfirmation !== true && target[1]?.unavailableFromSessionLookup !== true) {
        pendingLookupStops.add(target[0])
      }
    }
  })
  return results.every(result => result.status === 'fulfilled' && result.value)
}

async function closeComparison(): Promise<void> {
  if (closing.value) return
  closing.value = true
  stopError.value = false
  if (await stopBoth()) {
    backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: props.repositoryPath,
      subject: copy.compare, identityKey: `${props.tabId}:stop` })
    emit('close')
  }
  else {
    closing.value = false
    stopError.value = true
  }
}

onUnmounted(() => { if (!closing.value) void stopBoth() })

async function refreshPair(): Promise<void> {
  if (closing.value) return
  stopError.value = false
  if (!(await stopBoth())) {
    if (!closing.value) stopError.value = true
    return
  }
  backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.compare, identityKey: `${props.tabId}:stop` })
  if (closing.value) return
  pair.value = { tabId: props.tabId, repositoryPath: props.repositoryPath,
    pullRequestId: props.pullRequestId, baseRevision: props.baseRevision, headRevision: props.headRevision,
    baseChangedPaths: props.baseChangedPaths ?? [], headChangedPaths: props.headChangedPaths ?? [],
    changedPathsComplete: props.changedPathsComplete }
  copiedFrom.value = null
  configurationError.value = null
  confirmingOverwrite.value = false
}

async function retryStop(): Promise<void> {
  if (stale.value) await refreshPair()
  else await closeComparison()
}

function requestCopyConfiguration(): void {
  const before = baseState.value
  if (stale.value || copying.value || beforeSessionBlocked.value || repositoryLost(headState.value)
    || !before?.identity || !headState.value?.settings
    || copySettingsMatch.value) return
  if (before.settings !== null) {
    confirmingOverwrite.value = true
    return
  }
  void copyConfiguration()
}

async function copyConfiguration(): Promise<void> {
  const identity = baseState.value?.identity
  const source = headState.value?.settings
  const requestedPair = pair.value
  const requestedRepositoryEpoch = repositoryEpoch
  const currentCopy = () => !stale.value && !closing.value && !repositoryUnavailable.value
    && repositoryEpoch === requestedRepositoryEpoch && pair.value === requestedPair
  if (identity === undefined || identity === null || source === undefined || source === null
    || stale.value || copying.value || beforeSessionBlocked.value || repositoryLost(headState.value)
    || copySettingsMatch.value) return
  confirmingOverwrite.value = false
  copying.value = true
  copiedFrom.value = null
  configurationError.value = null
  const layers: PreviewProposalLayer[] = [{ scope: { kind: 'repository' }, proposal: source.proposal }]
  const context: ResolutionContext = { branchName: null, worktreeIdentity: null }
  try {
    if (active(baseState.value)) {
      const stopped = await store.stop(baseId.value)
      if (!currentCopy()) return
      if (!stopped || active(baseState.value) || beforeSessionBlocked.value) {
        configurationError.value = copy.copyConfigurationFailed
        return
      }
    }
    if (beforeSessionBlocked.value) { configurationError.value = copy.copyConfigurationFailed; return }
    await savePreviewProposal(identity, layers, context, baseState.value?.settings?.proposalSha256 ?? null)
    if (!currentCopy()) return
    if (beforeSessionBlocked.value || active(baseState.value)) {
      configurationError.value = copy.copyConfigurationFailed
      return
    }
    if (source.localAuthorization === null) await revokePreviewAuthorization(identity)
    else await authorizePreviewConfiguration(identity, source.localAuthorization)
    if (!currentCopy()) return
    await store.open(baseId.value, pair.value.repositoryPath, pair.value.pullRequestId,
      identity.revision, true)
    if (!currentCopy()) return
    const refreshed = baseState.value
    if (refreshed === null || refreshed.identity === null || refreshed.settings === null
      || refreshed.error !== null
      || refreshed.status.kind === 'unavailable' || refreshed.status.kind === 'rejected'
      || refreshed.status.kind === 'authorization'
      || refreshed.status.kind === 'conflict'
      || refreshed.identity.repositoryIdentity !== identity.repositoryIdentity
      || refreshed.identity.providerRepositoryId !== identity.providerRepositoryId
      || refreshed.identity.pullRequestId !== identity.pullRequestId
      || refreshed.identity.revision !== identity.revision
      || JSON.stringify(refreshed.settings.proposal) !== JSON.stringify(source.proposal)
      || JSON.stringify(refreshed.settings.localAuthorization) !== JSON.stringify(source.localAuthorization)) {
      configurationError.value = copy.copyConfigurationFailed
      return
    }
    copiedFrom.value = pair.value.headRevision
  } catch {
    if (currentCopy()) configurationError.value = copy.copyConfigurationFailed
  } finally {
    copying.value = false
  }
}

async function syncRoute(): Promise<void> {
  if (stale.value || repositoryUnavailable.value) return
  await Promise.allSettled([
    basePane.value?.openRoute(route.value),
    headPane.value?.openRoute(route.value),
  ])
}

defineExpose({
  closeComparison,
  focus: async () => { await nextTick(); closeButton.value?.focus() },
})
</script>

<template>
  <aside class="comparison-panel" :style="{ width: `${PREVIEW_COMPARISON_WIDTH_PX}px` }" :aria-label="copy.compare" data-ui="preview.comparison">
    <header class="comparison-header">
      <GcSectionHeader variant="panel" :title="copy.compare" class="flex-1" />
      <GcButton ref="closeButton" :aria-label="copy.close" @click="closeComparison">{{ copy.close }}</GcButton>
    </header>
    <GcToolbar :label="copy.compare" bordered>
      <template #start>
      <template v-if="!identicalRevisions">
        <GcTabs v-model="view" :label="copy.compare" :tabs="comparisonTabs" size="compact" />
        <GcButton v-if="active(baseState)" @click="store.stop(baseId)">{{ copy.stopBefore }}</GcButton>
        <GcButton v-if="active(headState)" @click="store.stop(headId)">{{ copy.stopAfter }}</GcButton>
      </template>
      <GcButton v-if="stale" data-ui="preview.refresh-pair" @click="refreshPair">{{ copy.refreshPair }}</GcButton>
      </template>
    </GcToolbar>
    <p v-if="!repositoryUnavailable && identicalRevisions" data-ui="preview.identical-revisions">{{ copy.sharedSession }}</p>
    <p v-if="!repositoryUnavailable && onDemand && !identicalRevisions" data-ui="preview.on-demand">{{ copy.onDemand }}</p>
    <p v-if="!repositoryUnavailable && !identicalRevisions && configurationMatch !== null" data-ui="preview.configuration-comparison">
      {{ !configurationMatch ? copy.configurationDifference
        : copySettingsMatch ? copy.configurationMatch : copy.configurationApprovalDifference }}
    </p>
    <p v-if="!repositoryUnavailable && !identicalRevisions && seedData" data-ui="preview.data-difference">{{ copy.dataDifference }}</p>
    <p v-if="!repositoryUnavailable && !identicalRevisions">{{ copy.independentState }}</p>
    <div v-if="!repositoryUnavailable && !identicalRevisions" class="comparison-route">
      <GcTextInput v-model="route" :aria-label="copy.routeToSync" />
      <GcButton :disabled="stale || pair.baseRevision === null || view !== 'sideBySide' || repositoryUnavailable" @click="syncRoute">{{ copy.syncRoute }}</GcButton>
    </div>
    <p v-if="!repositoryUnavailable && copiedFrom !== null" data-ui="preview.configuration-source">{{ copy.configurationSource(copiedFrom) }}</p>
    <div class="comparison-sides" :class="{ 'comparison-sides--single': identicalRevisions || view !== 'sideBySide' }">
      <section v-if="!identicalRevisions" :hidden="view === 'after'" class="comparison-side" :aria-label="copy.before" data-ui="preview.before">
        <p v-if="pair.baseRevision === null" role="status">{{ copy.baseAbsent }}</p>
        <template v-else>
          <GcPreviewPanel comparison ref="basePane" :key="baseId" :tab-id="baseId"
            :repository-path="pair.repositoryPath" :pull-request-id="pair.pullRequestId"
            :revision="pair.baseRevision" :width="PREVIEW_COMPARISON_WIDTH_PX"
            :changed-paths="stale ? pair.baseChangedPaths : baseChangedPaths"
            :changed-paths-complete="stale ? pair.changedPathsComplete : changedPathsComplete"
            :selected-path="stale ? null : baseSelectedPath"
            :selected-source-absent="!stale && baseSelectedSourceAbsent"
            :side-label="copy.before" :comparison-stale="stale" :start-allowed="canStart('base')"
            :comparison-viewport="viewport" :browser-visible="view !== 'after'" @viewport-change="viewport = $event" @close="closeComparison" />
          <GcButton v-if="baseState?.identity && headState?.settings && !repositoryUnavailable && !copySettingsMatch && !stale && !beforeSessionBlocked"
            :disabled="copying" data-ui="preview.copy-configuration" @click="requestCopyConfiguration">
            {{ copy.copyConfiguration }}
          </GcButton>
        </template>
      </section>
      <section :hidden="!identicalRevisions && view === 'before'" class="comparison-side" :aria-label="identicalRevisions ? copy.identicalRevisions : copy.after" data-ui="preview.after">
        <GcPreviewPanel comparison ref="headPane" :key="headId" :tab-id="headId"
          :repository-path="pair.repositoryPath" :pull-request-id="pair.pullRequestId"
          :revision="pair.headRevision" :width="PREVIEW_COMPARISON_WIDTH_PX"
          :changed-paths="stale ? pair.headChangedPaths : headChangedPaths"
          :changed-paths-complete="stale ? pair.changedPathsComplete : changedPathsComplete"
          :selected-path="stale ? null : selectedPath"
          :selected-source-absent="!stale && headSelectedSourceAbsent"
          :side-label="identicalRevisions ? copy.identicalRevisions : copy.after" :comparison-stale="stale" :start-allowed="canStart('head')"
          :comparison-viewport="viewport" :browser-visible="identicalRevisions || view !== 'before'" @viewport-change="viewport = $event" @close="closeComparison" />
      </section>
    </div>
    <GcModal v-if="confirmingOverwrite && !stale && !repositoryUnavailable" open role="alertdialog" :title="copy.overwriteTitle" @close="confirmingOverwrite = false">
      <p>{{ copy.overwriteDescription }}</p>
      <template #actions>
        <GcButton data-ui="preview.cancel-overwrite" variant="secondary" autofocus @click="confirmingOverwrite = false">{{ copy.cancelOverwrite }}</GcButton>
        <GcButton data-ui="preview.confirm-overwrite" variant="primary" :disabled="copying || beforeSessionBlocked" @click="copyConfiguration">{{ copy.confirmOverwrite }}</GcButton>
      </template>
    </GcModal>
  </aside>
</template>

<style scoped>
.comparison-panel { position: absolute; z-index: 3; inset: 0 0 0 auto; display: flex; flex-direction: column; max-width: 95vw; min-width: 0; background: var(--gc-elev); border-left: 1px solid var(--gc-bd); overflow: auto; }
.comparison-header, .comparison-route { display: flex; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.comparison-panel > p { padding: var(--gc-size-4) var(--gc-size-8); }
.comparison-route input { min-width: 0; flex: 1; }
.comparison-sides { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); flex: 1; min-height: 0; }
.comparison-sides--single { grid-template-columns: minmax(0, 1fr); }
.comparison-side { position: relative; min-width: 0; display: flex; flex-direction: column; }
.comparison-side[hidden] { display: none; }
.comparison-side > p { padding: var(--gc-size-16); }
@media (max-width: 900px) { .comparison-panel { inset: auto 0 0; width: 100% !important; max-width: none; height: 65%; } .comparison-sides { grid-template-columns: minmax(0, 1fr); } }
</style>
