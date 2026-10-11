<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, ref, watch } from 'vue'
import { unwrapIpc } from '@/api/ipcResult'
import { useOwnershipGaps } from '@/composables/useOwnershipGaps'
import GcOwnershipGaps from '@/components/molecules/GcOwnershipGaps.vue'
import { errorMessage } from '@/utils/ipcError'

import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcReviewAnalysisFileTree from '@/components/molecules/GcReviewAnalysisFileTree.vue'
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import GcReviewStackRail from '@/components/molecules/GcReviewStackRail.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import type { ReviewAnalysisRecovery, ReviewPageRecovery } from '@/stores/reviewAnalysis'
import { expansionNodeKey, useReviewDensity, type ReviewFoldGroup } from '@/composables/useReviewDensity'
import {
  REVIEW_ANALYSIS_COPY as copy,
  REVIEW_ANALYSIS_ICONS,
  REVIEW_DENSITY_OPTIONS,
  REVIEW_NODE_EXPANSION_BATCH_LIMIT,
  REVIEW_TREE_INDENT_PX,
  REVIEW_ROUTE_FILE_ROW_HEIGHT_PX,
  REVIEW_ROUTE_FILE_WINDOW_OVERSCAN,
  REVIEW_ROUTE_FILE_WINDOW_THRESHOLD,
  REVIEW_HOTSPOT_WINDOW_SECONDS,
  REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND,
  REVIEW_HOTSPOT_INDEX_POLL_MS,
} from '@/constants/reviewAnalysis'
import {
  commands,
  type FileHotspot,
  type FileHotspots,
  type ReviewAnalysis,
  type ReviewAnalysisManifest,
  type ReviewAnchor,
  type ReviewBranch,
  type ReviewDensity,
  type ReviewFile,
  type ReviewNodeId,
  type ReviewSection,
  type ReviewStack,
  type ReviewStackTree,
  type SetReviewDensityRequest,
  type SetReviewNodeExpandedRequest,
  type SetReviewNodesExpandedRequest,
} from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  repositoryPath?: string | null
  analysis: ReviewAnalysis | null
  manifest?: ReviewAnalysisManifest | null
  pageErrors?: Readonly<Record<number, string>>
  pageLoading?: Readonly<Record<number, boolean>>
  pageRecoveries?: Readonly<Record<number, ReviewPageRecovery>>
  density: ReviewDensity
  densityBusy?: boolean
  expandedNodeKeysByStackId?: ReadonlyMap<string, ReadonlySet<string>>
  selectedStackId?: string | null
  selectedAnchor?: ReviewAnchor | null
  error?: string | null
  showFailureDetail?: boolean
  recovery?: ReviewAnalysisRecovery | null
  repositoryUnavailable?: boolean
  loading?: boolean
  analyzing?: boolean
}>(), {
  expandedNodeKeysByStackId: () => new Map(),
  densityBusy: false,
  selectedStackId: null,
  selectedAnchor: null,
  error: null,
  showFailureDetail: true,
  recovery: null,
  repositoryUnavailable: false,
  loading: false,
  analyzing: false,
  manifest: null,
  pageErrors: () => ({}),
  pageLoading: () => ({}),
  pageRecoveries: () => ({}),
})

const emit = defineEmits<{
  selectAnchor: [anchor: ReviewAnchor]
  selectStack: [stack: ReviewStack | null]
  setDensity: [request: SetReviewDensityRequest]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  setNodesExpanded: [request: SetReviewNodesExpandedRequest]
  analyze: []
  linkRepository: []
  requestOrdinal: [ordinal: number]
}>()

interface OrderedFile {
  file: ReviewFile
  level: number
  branch: ReviewBranch | null
}

interface StackFileGroup {
  stack: ReviewStack
  files: readonly OrderedFile[]
  foldGroups: readonly ReviewFoldGroup[]
}

interface RouteFileRow {
  stack: ReviewStack
  entry: OrderedFile
  ordinal: number
  firstInStack: boolean
}

const view = useReviewDensity(
  () => props.analysis,
  () => props.density,
  () => props.expandedNodeKeysByStackId,
)
const hotspotResult = ref<FileHotspots | null>(null)
const ownership = useOwnershipGaps(() => props.repositoryPath)
const hotspotError = ref<string | null>(null)
let hotspotRequest = 0
watch(() => [props.repositoryPath, props.analysis?.scope.headOid,
  ownership.repositoryAvailable.value, ownership.repositoryRevision.value] as const,
async ([path, , repositoryAvailable], previous, onCleanup) => {
  const request = ++hotspotRequest
  let timer: ReturnType<typeof setTimeout> | null = null
  onCleanup(() => {
    hotspotRequest += 1
    if (timer !== null) clearTimeout(timer)
  })
  hotspotResult.value = path === null || path === undefined || !repositoryAvailable
    ? { state: 'unavailable', reason: copy.hotspotsRepositoryUnavailable }
    : previous?.[0] === path && previous[2] && hotspotResult.value?.state === 'unavailable' ? hotspotResult.value : null
  if (previous?.[0] !== path || !repositoryAvailable) hotspotError.value = null
  if (path === null || path === undefined || !repositoryAvailable) return
  const repositoryPath = path
  const current = (): boolean => request === hotspotRequest
  const since = Math.floor(Date.now() / REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
  async function readHotspots(): Promise<void> {
    try {
      const result = unwrapIpc(await commands.getFileHotspots(repositoryPath, since))
      if (!current()) return
      hotspotResult.value = result
      hotspotError.value = null
      if (result.state === 'indexBuilding' || result.state === 'snapshotReplaced') {
        timer = setTimeout(() => { timer = null; void readHotspots() }, REVIEW_HOTSPOT_INDEX_POLL_MS)
      }
    } catch (reason: unknown) {
      if (current()) {
        hotspotResult.value = null
        hotspotError.value = errorMessage(reason, copy.hotspotsUnavailable)
      }
    }
  }
  await readHotspots()
}, { immediate: true })
const hotspotsByPath = computed(() => new Map<string, FileHotspot>(
  hotspotResult.value?.state === 'available'
    ? hotspotResult.value.files.filter(file => file.hotspot).map(file => [file.path, file])
    : [],
))
const expandedNodeKeysByStackId = computed(() => props.expandedNodeKeysByStackId)

const confidence = computed(() => props.analysis?.confidence === null || props.analysis?.confidence === undefined
  ? null
  : `${Math.round(props.analysis.confidence * 100)}%`)
const needsRepository = computed(() => props.repositoryUnavailable)
const canLinkRepository = computed(() => props.recovery === 'linkLocalRepository')
const panelTitle = computed(() => needsRepository.value ? copy.noPlanTitle
  : props.analysis?.intent ?? (props.error === null ? copy.noPlanTitle : copy.unavailableTitle))
const emptyDetail = computed(() => {
  if (needsRepository.value) return props.showFailureDetail ? props.error ?? undefined : undefined
  return props.error === null ? copy.noPlanBody : copy.unavailableBody
})
const busy = computed(() => props.loading || props.analyzing)
const actionLabel = computed(() => {
  if (props.error !== null) return copy.retry
  return props.analysis === null ? copy.analyze : copy.reanalyze
})
const densityLabel = computed(() => REVIEW_DENSITY_OPTIONS.find((option) => option.value === props.density)?.label ?? props.density)
const announcement = computed(() => copy.densityAnnouncement(densityLabel.value, view.visibleCount.value, view.foldedCount.value))

function groupsByParent(kind: ReviewNodeId['kind']): ReadonlyMap<string, readonly ReviewFoldGroup[]> {
  const grouped = new Map<string, ReviewFoldGroup[]>()
  for (const group of view.foldGroups.value) {
    if (group.nodeIds[0]?.kind !== kind) continue
    const bucket = grouped.get(group.parentId) ?? []
    bucket.push(group)
    grouped.set(group.parentId, bucket)
  }
  return grouped
}

const stackFoldGroups = computed(() => groupsByParent('file'))
const fileFoldGroups = computed(() => groupsByParent('section'))

function orderedFiles(
  stack: ReviewStack,
  tree: ReviewStackTree | undefined,
  filesById: ReadonlyMap<string, ReviewFile>,
): readonly OrderedFile[] {
  const branches = (tree?.tree.branches ?? []).filter((branch) => filesById.has(branch.parentId) && filesById.has(branch.childId))
  const children = new Map<string, ReviewBranch[]>()
  const parentOf = new Map<string, ReviewBranch>()
  for (const branch of branches) {
    const current = children.get(branch.parentId) ?? []
    current.push(branch)
    children.set(branch.parentId, current)
    parentOf.set(branch.childId, branch)
  }
  for (const siblings of children.values()) siblings.sort((left, right) => left.order - right.order)
  const result: OrderedFile[] = []
  const visited = new Set<string>()
  const pending: { fileId: string; level: number; branch: ReviewBranch | null }[] = []
  for (const rootId of stack.fileIds) {
    if (!filesById.has(rootId) || parentOf.has(rootId) || visited.has(rootId)) continue
    pending.push({ fileId: rootId, level: 0, branch: null })
    while (pending.length > 0) {
      const current = pending.pop()
      if (current === undefined) break
      if (visited.has(current.fileId)) continue
      const file = filesById.get(current.fileId)
      if (file === undefined) continue
      visited.add(current.fileId)
      result.push({ file, level: current.level, branch: current.branch })
      const siblings = children.get(current.fileId) ?? []
      for (let index = siblings.length - 1; index >= 0; index -= 1) {
        const child = siblings[index]
        if (child !== undefined) pending.push({ fileId: child.childId, level: current.level + 1, branch: child })
      }
    }
  }
  return result
}

const stackFileGroups = computed<readonly StackFileGroup[]>(() => {
  const analysis = props.analysis
  if (analysis === null) return []
  const filesById = new Map(view.visibleFiles.value.map((file) => [file.id, file]))
  const treeByStackId = new Map(analysis.fileTree.map((tree) => [tree.stackId, tree]))
  const selected = props.selectedStackId
  return analysis.stacks
    .filter((stack) => selected === null || stack.id === selected)
    .map((stack) => ({
      stack,
      files: orderedFiles(stack, treeByStackId.get(stack.id), filesById),
      foldGroups: stackFoldGroups.value.get(stack.id) ?? [],
    }))
})
const routeScrollTop = ref(0)
const routeViewportHeight = ref(600)
const routeViewport = ref<HTMLElement | null>(null)
watch(routeViewport, (element, _previous, onCleanup) => {
  if (element === null) return
  const measure = (): void => { routeViewportHeight.value = element.clientHeight }
  measure()
  if (typeof ResizeObserver === 'undefined') return
  const observer = new ResizeObserver(measure)
  observer.observe(element)
  onCleanup(() => observer.disconnect())
}, { flush: 'post' })
watch(() => props.selectedStackId, () => {
  routeScrollTop.value = 0
  if (routeViewport.value !== null) routeViewport.value.scrollTop = 0
})
function scrollRoute(event: Event): void {
  if (!(event.target instanceof HTMLElement)) return
  routeScrollTop.value = event.target.scrollTop
  routeViewportHeight.value = event.target.clientHeight
}
const routeRows = computed<readonly RouteFileRow[]>(() => {
  const rows: RouteFileRow[] = []
  for (const group of stackFileGroups.value) {
    group.files.forEach((entry, index) => rows.push({
      stack: group.stack, entry, ordinal: rows.length, firstInStack: index === 0,
    }))
  }
  return rows
})
const routeFileCount = computed(() => routeRows.value.length)
const activeRouteFileId = ref<string | null>(null)
const expandedRouteRows = computed(() => routeRows.value.filter(row =>
  props.expandedNodeKeysByStackId.get(row.stack.id)?.has(expansionNodeKey({ kind: 'file', fileId: row.entry.file.id }))))
function nextExpandedRouteFileId(afterFileId: string | null, excludedFileId: string | null = null): string | null {
  const afterRow = routeRows.value.find(row => row.entry.file.id === afterFileId)
  const available = expandedRouteRows.value.filter(row => row.entry.file.id !== excludedFileId)
  return (available.find(row => afterRow === undefined || row.ordinal > afterRow.ordinal) ?? available[0])?.entry.file.id ?? null
}
watch(expandedRouteRows, (rows) => {
  if (activeRouteFileId.value !== null && rows.some(row => row.entry.file.id === activeRouteFileId.value)) return
  activeRouteFileId.value = nextExpandedRouteFileId(activeRouteFileId.value)
}, { immediate: true })
const activeRouteFile = computed(() => routeRows.value.find(row => row.entry.file.id === activeRouteFileId.value) ?? null)
const routeWindowStart = computed(() => routeFileCount.value <= REVIEW_ROUTE_FILE_WINDOW_THRESHOLD ? 0
  : Math.max(0, Math.floor(routeScrollTop.value / REVIEW_ROUTE_FILE_ROW_HEIGHT_PX) - REVIEW_ROUTE_FILE_WINDOW_OVERSCAN))
const routeWindowEnd = computed(() => routeFileCount.value <= REVIEW_ROUTE_FILE_WINDOW_THRESHOLD ? routeFileCount.value
  : Math.min(routeFileCount.value, Math.ceil((routeScrollTop.value + routeViewportHeight.value) / REVIEW_ROUTE_FILE_ROW_HEIGHT_PX) + REVIEW_ROUTE_FILE_WINDOW_OVERSCAN))
const selectedStack = computed<ReviewStack | null>(() => {
  const selected = props.selectedStackId
  if (selected === null) return null
  return props.analysis?.stacks.find((stack) => stack.id === selected) ?? null
})

const allFolded = computed(() => props.analysis !== null
  && view.visibleCount.value === 0
  && view.foldedCount.value > 0)

function sectionsOf(file: ReviewFile): readonly ReviewSection[] {
  return view.visibleSections.value.get(file.id) ?? []
}

function chooseDensity(density: ReviewDensity): void {
  if (props.analysis === null || props.densityBusy || density === props.density) return
  emit('setDensity', { providerAccountId: props.analysis.scope.providerAccountId, density })
}

function unfold(group: ReviewFoldGroup): void {
  const analysis = props.analysis
  if (analysis === null) return
  for (let index = 0; index < group.nodeIds.length; index += REVIEW_NODE_EXPANSION_BATCH_LIMIT) {
    emit('setNodesExpanded', { scope: analysis.scope,
      nodeIds: group.nodeIds.slice(index, index + REVIEW_NODE_EXPANSION_BATCH_LIMIT), expanded: true })
  }
}

function updateRouteNode(request: SetReviewNodeExpandedRequest): void {
  if (request.nodeId.kind === 'file') {
    if (request.expanded) activeRouteFileId.value = request.nodeId.fileId
    else if (activeRouteFileId.value === request.nodeId.fileId) {
      activeRouteFileId.value = nextExpandedRouteFileId(request.nodeId.fileId, request.nodeId.fileId)
    }
  }
  emit('setNodeExpanded', request)
}

const selectedPageOrdinal = computed(() => props.selectedStackId === null ? -1
  : props.manifest?.stackIds.indexOf(props.selectedStackId) ?? -1)
</script>

<template>
  <aside class="review-analysis-panel" :aria-label="copy.title">
    <GcMessageRelay v-if="error !== null && !needsRepository" :message="error" />
    <header class="review-analysis-header">
      <div class="review-analysis-identity">
        <p class="review-analysis-kicker">{{ copy.title }}</p>
        <h2>{{ panelTitle }}</h2>
      </div>
      <GcSettingsSegmented
        v-if="!needsRepository"
        :label="copy.density"
        :model-value="density"
        :options="REVIEW_DENSITY_OPTIONS"
        :disabled="analysis === null || densityBusy"
        @update:model-value="chooseDensity"
      />
    </header>
    <div class="review-analysis-actions">
      <GcButton
        v-if="!needsRepository && !canLinkRepository && (error === null || recovery !== null)"
        :variant="error === null ? 'ghost' : 'primary'"
        :disabled="busy"
        @click="emit('analyze')"
      >{{ actionLabel }}</GcButton>
      <GcButton v-if="!needsRepository && canLinkRepository && analysis !== null" variant="primary" @click="emit('linkRepository')">{{ copy.linkLocalRepository }}</GcButton>
      <p class="review-analysis-announcement" aria-live="polite">{{ analysis === null || needsRepository ? '' : announcement }}</p>
    </div>
    <div v-if="(analysis === null || needsRepository) && !busy" class="review-analysis-empty">
      <GcEmptyState
        :icon="REVIEW_ANALYSIS_ICONS.noPlan"
        :line="needsRepository || error === null ? copy.noPlanTitle : copy.unavailableTitle"
        :detail="emptyDetail"
      />
      <GcButton v-if="canLinkRepository" variant="primary" @click="emit('linkRepository')">{{ copy.linkLocalRepository }}</GcButton>
    </div>
    <template v-if="analysis !== null && !needsRepository">
      <p v-if="hotspotResult?.state === 'unavailable' && hotspotError === null" class="review-analysis-unavailable" role="status">{{ copy.hotspotsUnavailable }}</p>
      <GcOwnershipGaps :result="ownership.result.value" :freshness="ownership.freshness.value" />
      <GcMessageRelay v-if="hotspotError !== null" :message="hotspotError" />
      <section class="review-analysis-intent">
        <p class="review-analysis-label">{{ copy.intent }}</p>
        <p>{{ analysis.summary }}</p>
        <p v-if="confidence !== null" class="review-analysis-confidence">{{ copy.confidence }}: {{ confidence }}</p>
      </section>
      <section class="review-analysis-route" :aria-label="copy.stacks">
        <div class="review-analysis-route-header">
          <p class="review-analysis-label">{{ copy.stacks }}</p>
          <button
            v-if="selectedStack !== null"
            type="button"
            class="review-analysis-clear-stack"
            @click="emit('selectStack', null)"
          >{{ copy.clearStack }}</button>
        </div>
        <GcReviewStackRail
          :analysis="analysis"
          :manifest="manifest"
          :page-errors="pageErrors"
          :page-loading="pageLoading"
          :page-recoveries="pageRecoveries"
          :selected-stack-id="selectedStackId"
          @select="emit('selectStack', $event)"
          @request-ordinal="emit('requestOrdinal', $event)"
        />
      </section>
      <section v-if="routeFileCount > REVIEW_ROUTE_FILE_WINDOW_THRESHOLD && activeRouteFile !== null" class="review-analysis-expanded-file" :aria-label="activeRouteFile.entry.file.path">
        <div class="review-analysis-expanded-file-header">
          <span :title="activeRouteFile.entry.file.path">{{ activeRouteFile.entry.file.path }}</span>
          <GcButton @click="updateRouteNode({ scope: analysis.scope, nodeId: { kind: 'file', fileId: activeRouteFile.entry.file.id }, expanded: false })">{{ copy.toggleFile(activeRouteFile.entry.file.path, true) }}</GcButton>
        </div>
        <GcReviewAnalysisFileTree
          :file="activeRouteFile.entry.file"
          :hotspot="hotspotsByPath.get(activeRouteFile.entry.file.path)"
          :scope="analysis.scope"
          :sections="sectionsOf(activeRouteFile.entry.file)"
          :fold-groups="fileFoldGroups.get(activeRouteFile.entry.file.id) ?? []"
          :expanded-node-keys="expandedNodeKeysByStackId.get(activeRouteFile.stack.id)"
          :selected-anchor="selectedAnchor"
          sections-only
          @select-anchor="emit('selectAnchor', $event)"
          @set-node-expanded="updateRouteNode"
          @unfold="unfold"
        />
      </section>
      <section ref="routeViewport" class="review-analysis-files" :aria-label="copy.files" @scroll="scrollRoute">
        <GcEmptyState
          v-if="allFolded"
          :icon="REVIEW_ANALYSIS_ICONS.allFolded"
          :line="copy.allFoldedTitle"
          :detail="copy.allFoldedBody"
        />
        <template v-if="routeFileCount > REVIEW_ROUTE_FILE_WINDOW_THRESHOLD">
          <div class="review-analysis-virtual-route" :style="{ height: `${routeFileCount * REVIEW_ROUTE_FILE_ROW_HEIGHT_PX}px` }">
            <div
              v-for="row in routeRows.slice(routeWindowStart, routeWindowEnd)"
              :key="`${row.stack.id}:${row.entry.file.id}`"
              class="review-analysis-virtual-row"
              :data-route-ordinal="row.ordinal"
              :style="{ top: `${row.ordinal * REVIEW_ROUTE_FILE_ROW_HEIGHT_PX}px`, height: `${REVIEW_ROUTE_FILE_ROW_HEIGHT_PX}px` }"
            >
              <p v-if="row.firstInStack" class="review-analysis-stack-name">{{ row.stack.title }}</p>
              <p
                v-if="row.entry.branch !== null"
                :data-review-file-transition="row.entry.file.id"
                :style="{ marginLeft: `${row.entry.level * REVIEW_TREE_INDENT_PX}px` }"
                class="review-analysis-transition"
              >{{ row.entry.branch.explanation }}</p>
              <GcReviewAnalysisFileTree
                :file="row.entry.file"
                :hotspot="hotspotsByPath.get(row.entry.file.path)"
                :scope="analysis.scope"
                :sections="sectionsOf(row.entry.file)"
                :fold-groups="fileFoldGroups.get(row.entry.file.id) ?? []"
                :expanded-node-keys="expandedNodeKeysByStackId.get(row.stack.id)"
                :selected-anchor="selectedAnchor"
                :show-sections="false"
                :style="{ marginLeft: `${row.entry.level * REVIEW_TREE_INDENT_PX}px` }"
                @select-anchor="emit('selectAnchor', $event)"
                @set-node-expanded="updateRouteNode"
                @unfold="unfold"
              />
            </div>
          </div>
          <div v-for="group in stackFileGroups" :key="group.stack.id" class="review-analysis-stack-folds">
            <GcReviewFoldCard v-for="folded in group.foldGroups" :key="folded.id" :group="folded" @unfold="unfold" />
          </div>
        </template>
        <template v-else>
        <div v-for="group in stackFileGroups" :key="group.stack.id" class="review-analysis-stack-group">
          <p class="review-analysis-stack-name">{{ group.stack.title }}</p>
          <div class="review-analysis-stack-files">
            <template v-for="entry in group.files" :key="entry.file.id">
              <p
                v-if="entry.branch !== null"
                :data-review-file-transition="entry.file.id"
                :style="{ marginLeft: `${entry.level * REVIEW_TREE_INDENT_PX}px` }"
                class="review-analysis-transition"
              >{{ entry.branch.explanation }}</p>
              <GcReviewAnalysisFileTree
                :file="entry.file"
                :hotspot="hotspotsByPath.get(entry.file.path)"
                :scope="analysis.scope"
                :sections="sectionsOf(entry.file)"
                :fold-groups="fileFoldGroups.get(entry.file.id) ?? []"
                :expanded-node-keys="expandedNodeKeysByStackId.get(group.stack.id)"
                :selected-anchor="selectedAnchor"
                :style="{ marginLeft: `${entry.level * REVIEW_TREE_INDENT_PX}px` }"
                @select-anchor="emit('selectAnchor', $event)"
                @set-node-expanded="emit('setNodeExpanded', $event)"
                @unfold="unfold"
              />
            </template>
            <div v-if="group.foldGroups.length" class="review-analysis-stack-folds">
              <GcReviewFoldCard
                v-for="folded in group.foldGroups"
                :key="folded.id"
                :group="folded"
                @unfold="unfold"
              />
            </div>
          </div>
        </div>
        </template>
        <p v-if="selectedStackId !== null && selectedStack === null && pageErrors[selectedPageOrdinal]" role="status">
          <GcButton v-if="selectedPageOrdinal >= 0 && pageRecoveries[selectedPageOrdinal] === 'retry'" @click="emit('requestOrdinal', selectedPageOrdinal)">{{ copy.retry }}</GcButton>
          <GcButton v-else-if="pageRecoveries[selectedPageOrdinal] === 'reanalyze'" @click="emit('analyze')">{{ copy.reanalyze }}</GcButton>
        </p>
      </section>
    </template>
  </aside>
</template>

<style scoped>
.review-analysis-panel {
  display: flex;
  min-width: var(--gc-size-260);
  max-width: var(--gc-review-aside-width);
  flex-direction: column;
  overflow: hidden;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-8);
  background: var(--gc-bg);
  color: var(--gc-tx);
}
.review-analysis-header {
  display: flex;
  align-items: stretch;
  flex-direction: column;
  gap: var(--gc-size-10);
  border-bottom: var(--gc-size-1) solid var(--gc-bd);
  background: linear-gradient(120deg, var(--gc-panel), var(--gc-elev));
  padding: var(--gc-size-12);
}
.review-analysis-identity { min-width: 0; }
.review-analysis-panel h2, .review-analysis-intent > p { overflow-wrap: break-word; }
.review-analysis-kicker, .review-analysis-label {
  color: var(--gc-tx3);
  font-size: var(--gc-size-10);
  font-weight: 600;
  letter-spacing: var(--gc-section-tracking);
  text-transform: uppercase;
}
h2 { margin-top: var(--gc-size-4); font-size: var(--gc-size-14); font-weight: 650; line-height: var(--gc-line-identity); }
.review-analysis-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gc-size-8);
  border-bottom: var(--gc-size-1) solid var(--gc-bd2);
  padding: var(--gc-size-8) var(--gc-size-12);
}
.review-analysis-announcement { color: var(--gc-tx3); font-size: var(--gc-size-10_5); text-align: right; }
.review-analysis-empty { display: grid; justify-items: start; gap: var(--gc-size-8); padding: var(--gc-size-12); }
.review-analysis-intent { border-bottom: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-10) var(--gc-size-12); }
.review-analysis-intent > p:not(.review-analysis-label) {
  margin-top: var(--gc-size-5);
  color: var(--gc-tx2);
  font-size: var(--gc-size-11);
  line-height: var(--gc-line-body);
}
.review-analysis-confidence { color: var(--gc-tx3) !important; }
.review-analysis-route { border-bottom: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-10) 0 0; }
.review-analysis-route-header {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--gc-size-8);
  padding: 0 var(--gc-size-12) var(--gc-size-6);
}
.review-analysis-clear-stack { color: var(--gc-ac2); font-size: var(--gc-size-10_5); }
.review-analysis-clear-stack:hover { text-decoration: underline; }
.review-analysis-files { overflow-y: auto; padding: var(--gc-size-10) 0 var(--gc-size-12); }
.review-analysis-expanded-file { flex: none; max-height: 40%; overflow-y: auto; border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.review-analysis-expanded-file-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); padding: var(--gc-size-6) var(--gc-size-12); background: var(--gc-panel); }
.review-analysis-expanded-file-header span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.review-analysis-virtual-route { position: relative; margin: 0 var(--gc-size-12); }
.review-analysis-virtual-row {
  position: absolute;
  inset-inline: 0;
  box-sizing: border-box;
  overflow: hidden;
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: var(--gc-size-5);
}
.review-analysis-stack-group { margin: var(--gc-size-7) var(--gc-size-12) 0; }
.review-analysis-stack-name {
  color: var(--gc-tx3);
  font-size: var(--gc-size-10);
  font-weight: 600;
  letter-spacing: var(--gc-section-tracking);
  text-transform: uppercase;
}
.review-analysis-stack-files {
  margin-top: var(--gc-size-5);
  overflow: hidden;
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: var(--gc-size-5);
}
.review-analysis-stack-folds { display: grid; gap: var(--gc-size-5); padding: var(--gc-size-8); }
.review-analysis-transition {
  padding: var(--gc-size-6) var(--gc-size-8) var(--gc-size-2);
  color: var(--gc-tx3);
  font-size: var(--gc-size-10_5);
  line-height: var(--gc-line-body);
}
.review-analysis-virtual-row .review-analysis-stack-name,
.review-analysis-virtual-row .review-analysis-transition { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.review-analysis-clear-stack:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
@media (max-width: 760px) { .review-analysis-panel { min-width: 0; max-width: none; width: 100%; } }
</style>
