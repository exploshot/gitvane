import { computed, nextTick, onMounted, ref, watch } from 'vue'
import GcCanvasHost from '@/components/organisms/GcCanvasHost.vue'
import { useReviewConstellationScene } from '@/composables/useReviewConstellationScene'
import { reviewSelectionFallback } from '@/composables/useReviewConstellationLayout'
import { useReviewDensity } from '@/composables/useReviewDensity'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_SHORTCUT_KEYS } from '@/constants/reviewShortcuts'
import { REVIEW_ANALYSIS_COPY, REVIEW_CANVAS_ARIA, REVIEW_CANVAS_NODE_COPY as nodeCopy, REVIEW_CONSTELLATION_COPY as copy, REVIEW_NODE_EXPANSION_BATCH_LIMIT, REVIEW_RECOVERY_COPY, reviewProgressFraction, reviewProgressTaskDetail } from '@/constants/reviewAnalysis'
import { BACKGROUND_TASK_PERCENT } from '@/constants/backgroundTasks'
import { REVIEW_CANVAS_FOCUS_INSETS, REVIEW_CANVAS_ZOOM_STEP } from '@/constants/reviewCanvas'
import type { ReviewCanvasCard } from '@/composables/useReviewConstellationLayout'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'
import type { ReviewConstellationEmit, ReviewConstellationProps } from '@/composables/reviewConstellationTypes'
import type { DiffFile, ReviewAnchor, ReviewDensity, ReviewFile, ReviewNodeId, ReviewSection, ReviewStack } from '@/types/generated/bindings'

const ESCAPE_KEY = 'Escape'

export function useReviewConstellationController(props: Readonly<Required<ReviewConstellationProps>>, emit: ReviewConstellationEmit) {
const expandedCardIds = ref<readonly string[]>([])
const selectedId = ref<string | null>(null)
const pendingNodeId = ref<string | null>(null)
const marks = useReviewMarksStore()
const announcement = ref('')
const layoutMode = ref<'tree' | 'source'>('tree')
function setLayoutMode(mode: 'tree' | 'source'): void { layoutMode.value = mode }
const canvasRef = ref<InstanceType<typeof GcCanvasHost> | null>(null)
const hoveredNodeId = ref<string | null>(null)
const pendingStackFocus = ref(false)

const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodeKeysByStackId)
const scene = useReviewConstellationScene(props, view, expandedCardIds, selectedId, hoveredNodeId, layoutMode)
const { constellation, fullConstellation, layout, viewport, currentStepId, stacks,
  simplified, measured, measurementInteractionRevision, previewFileIds, nodeRect } = scene
const steps = computed(() => {
  const visibleIds = new Set(layout.value.nodes.map(node => node.id))
  return constellation.value.steps.filter(id => visibleIds.has(id))
})
const stepIndex = computed(() => Math.max(0, selectedId.value === null ? 0 : steps.value.indexOf(selectedId.value)))
const stepTotal = computed(() => steps.value.length)
const scopeTotal = computed(() => {
  const files = props.analysis?.files ?? []
  const stack = props.analysis?.stacks.find(entry => entry.id === props.selectedStackId)
  const selectedFiles = props.selectedStackId === null ? files
    : stack === undefined ? [] : files.filter(file => stack.fileIds.includes(file.id))
  return selectedFiles.reduce((total, file) => total + Math.max(1, file.sectionTree?.sections.length ?? 0), 0)
})
const foldedCount = computed(() => Math.max(0, scopeTotal.value - stepTotal.value))
const stepNumber = computed(() => (stepTotal.value === 0 ? 0 : Math.min(stepIndex.value + 1, stepTotal.value)))
const stepCounter = computed(() => copy.stepCounter(stepNumber.value, stepTotal.value))
const busy = computed(() => props.loading || props.analyzing)
const progressDetail = computed(() => reviewProgressTaskDetail(props.progress?.phase ?? null, props.progress, props.analyzing))
const progressPercent = computed(() => Math.round(reviewProgressFraction(props.progress, props.progress?.phase ?? null) * BACKGROUND_TASK_PERCENT))
const stackNumber = computed(() => {
  const selectedStack = currentStepId.value === null ? null : stackForStep(currentStepId.value)
  const index = stacks.value.findIndex((stack) => stack.id === (selectedStack?.id ?? props.selectedStackId))
  return index >= 0 ? index + 1 : 0
})
const positionLabel = computed(() => REVIEW_CANVAS_ARIA.positionPill(
  stepNumber.value,
  stepTotal.value,
  stackNumber.value,
  stacks.value.length,
))
const actionLabel = computed(() => {
  if (props.repositoryUnavailable || props.recovery === 'linkLocalRepository') return REVIEW_ANALYSIS_COPY.linkLocalRepository
  if (props.canRecover) return props.recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry
  if (props.error !== null && props.analysis === null) return REVIEW_ANALYSIS_COPY.retry
  return props.analysis === null ? REVIEW_ANALYSIS_COPY.analyze : REVIEW_ANALYSIS_COPY.reanalyze
})
const actionDisabled = computed(() => busy.value || props.recovering)
const emptyLine = computed(() => props.analysis === null ? REVIEW_ANALYSIS_COPY.noPlanTitle : copy.noSteps)
const emptyDetail = computed(() => props.analysis === null ? REVIEW_ANALYSIS_COPY.noPlanBody : undefined)

function primaryAction(): void {
  if (props.repositoryUnavailable || props.recovery === 'linkLocalRepository') emit('linkRepository')
  else if (props.canRecover) emit('recover')
  else emit('analyze')
}
watch(() => ({ scope: props.analysis?.scope, fileIds: previewFileIds.value }), (current, previous) => {
  if (previous !== undefined && current.scope === previous.scope
    && current.fileIds.length === previous.fileIds.length
    && current.fileIds.every((id, index) => id === previous.fileIds[index])) return
  emit('requestFileDiffs', current.fileIds)
}, { immediate: true })

function compactTitle(card: ReviewCanvasCard): string {
  if (card.kind === 'file') return card.file.path.split('/').at(-1) ?? card.file.path
  if (card.kind === 'section') {
    const path = scene.pathByFileId.value.get(card.fileId) ?? card.fileId
    return path.split('/').at(-1) ?? path
  }
  return copy.foldPreview(card.previewTitle ?? copy.noSteps)
}

function compactSummary(card: ReviewCanvasCard): string | null {
  return card.kind === 'section' ? card.section.title : null
}

function compactDirectory(card: ReviewCanvasCard): string | null {
  const path = card.kind === 'file' ? card.file.path
    : card.kind === 'section' ? scene.pathByFileId.value.get(card.fileId) : null
  return path === null || path === undefined ? null : path.slice(0, path.lastIndexOf('/') + 1)
}

function activateCompactCard(card: ReviewCanvasCard): void {
  if (card.kind === 'fold') {
    unfold(card.group)
    return
  }
  viewport.setZoom(1)
  goToStep(steps.value.indexOf(card.id))
  focusNode(card.id, true)
}

function anchorOf(section: ReviewSection): ReviewAnchor | null {
  return section.changedLineRanges[0] ?? null
}

function isExpanded(nodeId: string): boolean {
  return expandedCardIds.value.includes(nodeId)
}

function diffFor(fileId: string): DiffFile | null {
  return props.fileDiffs[fileId]?.diff ?? null
}

function pathFor(fileId: string): string {
  const path = scene.pathByFileId.value.get(fileId)
  if (path === undefined) throw new RangeError(fileId)
  return path
}

function openFullDiff(section: ReviewSection, fileId: string): void {
  emit('openFullDiff', { path: pathFor(fileId), anchor: anchorOf(section) })
}

function focusNode(id: string, force = true, defer = true): void {
  const focus = (): void => {
    if (!measured.value) return
    const node = layout.value.nodes.find((candidate) => candidate.id === id)
    if (node !== undefined) viewport.centerOn(nodeRect(node), true, force, REVIEW_CANVAS_FOCUS_INSETS)
  }
  if (defer) void nextTick(focus)
  else focus()
}

function firstStepForStack(stack: ReviewStack | null): string | null {
  const inStack = (id: string): boolean => {
    const card = constellation.value.cards.get(id)
    if (card === undefined || card.kind === 'fold') return false
    const fileId = card.kind === 'section' ? card.fileId : card.file.id
    return stack === null || stack.fileIds.includes(fileId)
  }
  return constellation.value.steps.find(id => inStack(id) && constellation.value.cards.get(id)?.kind === 'section')
    ?? constellation.value.steps.find(inStack) ?? null
}

function goToStep(index: number, focus = true): void {
  if (stepTotal.value === 0) return
  const clamped = Math.min(Math.max(index, 0), stepTotal.value - 1)
  selectedId.value = steps.value[clamped] ?? null
  const id = steps.value[clamped]
  if (id === undefined) return
  const card = constellation.value.cards.get(id)
  if (card === undefined || card.kind === 'fold') return
  if (card.kind === 'section') {
    emit('selectNode', { kind: 'section', fileId: card.fileId, sectionId: card.section.id })
    const anchor = anchorOf(card.section)
    if (anchor !== null) emit('selectAnchor', anchor)
  } else emit('selectNode', { kind: 'file', fileId: card.file.id })
  const stack = stackForStep(id)
  if (props.selectedStackId !== null && stack !== null && props.selectedStackId !== stack.id) emit('selectStack', stack)
  announcement.value = copy.movedTo(card.kind === 'section' ? card.section.title : card.file.path, clamped + 1, stepTotal.value)
  if (focus) {
    const restoreDetail = simplified.value && props.density !== '0.1x'
    if (restoreDetail) viewport.setZoom(1)
    focusNode(id, true)
  }
}

function stackForStep(id: string): ReviewStack | null {
  const node = constellation.value.nodes.find((candidate) => candidate.id === id)
  return stacks.value.find((stack) => stack.id === node?.stackId) ?? null
}

function adjacentStackOrdinal(direction: number): number {
  const currentStackId = props.selectedStackId ?? (currentStepId.value === null ? null : stackForStep(currentStepId.value)?.id)
  const ids = props.manifest?.stackIds ?? stacks.value.map(stack => stack.id)
  return ids.indexOf(currentStackId ?? '') + direction
}

function stepFrom(nodeId: string, direction: number): void {
  const index = steps.value.indexOf(nodeId)
  if (index < 0) return
  if (index + direction >= 0 && index + direction < steps.value.length) goToStep(index + direction)
  else {
    const ordinal = adjacentStackOrdinal(direction)
    if (ordinal < 0 || ordinal >= (props.manifest?.stackIds.length ?? stacks.value.length)) return
    const stackId = props.manifest?.stackIds[ordinal] ?? stacks.value[ordinal]?.id
    const stack = stacks.value.find(entry => entry.id === stackId)
    if (stack === undefined) emit('requestOrdinal', ordinal)
    else moveStack(direction)
  }
}

function stepDisabled(nodeId: string, direction: number): boolean {
  const index = steps.value.indexOf(nodeId) + direction
  return (index < 0 || index >= steps.value.length)
    && (adjacentStackOrdinal(direction) < 0 || adjacentStackOrdinal(direction) >= (props.manifest?.stackIds.length ?? stacks.value.length))
}

const fileStartIndexes = computed<readonly number[]>(() => {
  const starts: number[] = []
  let currentFileId: string | null = null
  steps.value.forEach((step, index) => {
    const card = constellation.value.cards.get(step)
    if (card === undefined || card.kind === 'fold') return
    const fileId = card.kind === 'section' ? card.fileId : card.file.id
    if (fileId !== currentFileId) {
      currentFileId = fileId
      starts.push(index)
    }
  })
  return starts
})

function nextStep(): void {
  const id = currentStepId.value
  if (id === null) return
  stepFrom(id, 1)
}

function previousStep(): void {
  const id = currentStepId.value
  if (id === null) return
  stepFrom(id, -1)
}

function nextFile(): void {
  const next = fileStartIndexes.value.find((start) => start > stepIndex.value)
  if (next === undefined) {
    announcement.value = copy.atLastFile
    return
  }
  goToFileStep(next)
}

function goToFileStep(index: number): void {
  goToStep(index)
}

function previousFile(): void {
  const starts = fileStartIndexes.value
  const currentStart = [...starts].reverse().find((start) => start <= stepIndex.value) ?? 0
  const previous = [...starts].reverse().find((start) => start < currentStart)
  if (previous === undefined) {
    announcement.value = copy.atFirstFile
    return
  }
  goToFileStep(previous)
}

function toggleExpanded(nodeId: string): void {
  if (isExpanded(nodeId)) {
    expandedCardIds.value = expandedCardIds.value.filter((candidate) => candidate !== nodeId)
  } else {
    expandedCardIds.value = [...expandedCardIds.value, nodeId]
  }
  const index = steps.value.indexOf(nodeId)
  if (index >= 0) goToStep(index)
}

function onNodeKeydown(nodeId: string, event: KeyboardEvent): void {
  if (REVIEW_SHORTCUT_KEYS.toggleExpandNode.includes(event.key)) {
    event.preventDefault()
    toggleExpanded(nodeId)
    return
  }
  if (event.key === ESCAPE_KEY && isExpanded(nodeId)) {
    event.preventDefault()
    toggleExpanded(nodeId)
  }
}

function unfold(group: ReviewFoldGroup): void {
  const scope = props.analysis?.scope
  if (scope === undefined) return
  for (let index = 0; index < group.nodeIds.length; index += REVIEW_NODE_EXPANSION_BATCH_LIMIT) {
    emit('setNodesExpanded', {
      scope,
      nodeIds: group.nodeIds.slice(index, index + REVIEW_NODE_EXPANSION_BATCH_LIMIT),
      expanded: true,
    })
  }
}

function chooseDensity(density: ReviewDensity): void {
  const scope = props.analysis?.scope
  if (scope === undefined || props.densityBusy || density === props.density) return
  emit('setDensity', { providerAccountId: scope.providerAccountId, density })
}

function selectNode(node: ReviewNodeId): void {
  const file = props.analysis?.files.find(file => file.id === node.fileId)
  const scope = props.analysis?.scope
  if (file === undefined || scope === undefined) return
  const id = node.kind === 'section' ? `section:${file.id}:${node.sectionId}`
    : fullConstellation.value.fileNodeIds.find(id => {
      const card = fullConstellation.value.cards.get(id)
      return card?.kind === 'section' ? card.fileId === file.id : card?.kind === 'file' && card.file.id === file.id
    })
  if (id === undefined) return
  const index = steps.value.indexOf(id)
  if (index >= 0) { viewport.setZoom(1); goToStep(index); return }
  const card = fullConstellation.value.cards.get(id)
  if (card === undefined || card.kind === 'fold') return
  pendingNodeId.value = id
  const nodeId: ReviewNodeId = card.kind === 'file' ? { kind: 'file', fileId: card.file.id }
    : { kind: 'section', fileId: card.fileId, sectionId: card.section.id }
  emit('setNodeExpanded', { scope, nodeId, expanded: true })
}

function selectFile(file: ReviewFile): void {
  selectNode({ kind: 'file', fileId: file.id })
}

function markCurrentRead(): void {
  const card = selectedId.value === null ? undefined : constellation.value.cards.get(selectedId.value)
  if (card?.kind === 'section') void marks.toggle({ kind: 'section', fileId: card.fileId, sectionId: card.section.id })
  else if (card?.kind === 'file') void marks.toggle({ kind: 'file', fileId: card.file.id })
}

const selectedFileId = computed(() => {
  const card = selectedId.value === null ? undefined : constellation.value.cards.get(selectedId.value)
  return card?.kind === 'section' ? card.fileId : card?.kind === 'file' ? card.file.id : null
})
const foldedSectionIds = computed(() => {
  const visible = new Set(steps.value)
  return fullConstellation.value.steps.filter(id => !visible.has(id))
})
const olderSections = computed(() => {
  const nodes = new Map<string, ReviewNodeId>()
  for (const mark of marks.marks.olderHead) {
    const node = marks.currentSection(mark.nodeId)
    if (node?.kind !== 'section' || !['olderHead', 'changed'].includes(marks.status(node))) continue
    const id = `section:${node.fileId}:${node.sectionId}`
    if (fullConstellation.value.cards.has(id)) nodes.set(id, node)
  }
  return [...nodes.values()]
})
const changedSections = computed(() => olderSections.value.filter(node => marks.status(node) === 'changed'))
function showOlderSection(): void {
  const node = changedSections.value[0] ?? olderSections.value[0]
  if (node !== undefined) selectNode(node)
}
function canvasCenter(): { x: number; y: number } {
  const bounds = canvasRef.value?.element?.getBoundingClientRect()
  if (bounds === undefined) return { x: 0, y: 0 }
  return { x: bounds.left + bounds.width / 2, y: bounds.top + bounds.height / 2 }
}

function zoomIn(): void {
  const center = canvasCenter()
  viewport.zoomAt(REVIEW_CANVAS_ZOOM_STEP, center.x, center.y)
}

function zoomOut(): void {
  const center = canvasCenter()
  viewport.zoomAt(1 / REVIEW_CANVAS_ZOOM_STEP, center.x, center.y)
}

function centerFromMinimap(point: { x: number; y: number }): void {
  viewport.centerOn({ left: point.x, top: point.y, width: 0, height: 0 }, false)
}

function chooseStack(stack: ReviewStack | null): void {
  if (props.selectedStackId === (stack?.id ?? null)) {
    const id = firstStepForStack(stack)
    if (id !== null) goToStep(steps.value.indexOf(id))
    else viewport.fitToView()
    return
  }
  pendingStackFocus.value = true
  emit('selectStack', stack)
}

function moveStack(direction: number): void {
  const ordinal = adjacentStackOrdinal(direction)
  const stackId = props.manifest?.stackIds[ordinal] ?? stacks.value[ordinal]?.id
  if (stackId === undefined) return
  const stack = stacks.value.find(entry => entry.id === stackId)
  if (stack === undefined) { emit('requestOrdinal', ordinal); return }
  announcement.value = nodeCopy.crossToStack(stack.title)
  pendingStackFocus.value = true
  emit('selectStack', stack)
}

function toggleExpandCurrent(): void {
  const id = currentStepId.value
  if (id === null) return
  toggleExpanded(id)
}

function focusMeasuredCanvas(stackFocus: boolean): void {
  if (!measured.value) return
  const stack = stacks.value.find((entry) => entry.id === props.selectedStackId) ?? null
  const id = stackFocus && stack !== null ? firstStepForStack(stack) : selectedId.value ?? firstStepForStack(stack)
  if (id !== null) selectedId.value = id
  viewport.fitToView()
  if (stackFocus && id !== null) {
    viewport.setZoom(1)
    focusNode(id, true, false)
  }
}

watch(() => props.analysis?.scope, () => {
  selectedId.value = null
  pendingNodeId.value = null
  expandedCardIds.value = []
})
watch(steps, () => {
  const pendingIndex = pendingNodeId.value === null ? -1 : steps.value.indexOf(pendingNodeId.value)
  if (pendingIndex >= 0) {
    pendingNodeId.value = null
    goToStep(pendingIndex)
    return
  }
  const fallback = reviewSelectionFallback(selectedId.value, fullConstellation.value.nodes, new Set(steps.value))
  const stack = stacks.value.find(stack => stack.id === props.selectedStackId) ?? null
  const id = fallback ?? firstStepForStack(stack) ?? steps.value[0] ?? null
  if (id === selectedId.value) return
  if (id !== null) selectedId.value = id
  else selectedId.value = null
}, { immediate: true })
watch(() => props.analysis, () => {
  void nextTick(() => focusMeasuredCanvas(false))
}, { flush: 'post' })
watch(() => props.selectedStackId, () => {
  const stack = stacks.value.find(entry => entry.id === props.selectedStackId) ?? null
  const id = firstStepForStack(stack)
  if (id !== null) goToStep(steps.value.indexOf(id), false)
  const selectedAtSwitch = selectedId.value
  void nextTick(() => {
    if (selectedId.value === selectedAtSwitch) focusMeasuredCanvas(true)
  })
}, { flush: 'post' })
watch([layoutMode, () => props.density], () => {
  void nextTick(() => focusMeasuredCanvas(false))
})
watch(layout, () => {
  const id = currentStepId.value
  if (id !== null && expandedCardIds.value.includes(id)) focusNode(id)
}, { flush: 'post' })

watch(measured, (isMeasured, wasMeasured) => {
  if (!isMeasured || wasMeasured) return
  const stackFocus = pendingStackFocus.value
  const interactedBeforeMeasurement = viewport.interactionRevision.value !== measurementInteractionRevision.value
  measurementInteractionRevision.value = viewport.interactionRevision.value
  pendingStackFocus.value = false
  if (stackFocus || !interactedBeforeMeasurement) focusMeasuredCanvas(stackFocus)
})

onMounted(() => {
  const element = canvasRef.value?.element
  if (element) {
    viewport.attach(element)
    if (measured.value) focusMeasuredCanvas(false)
  }
})
return { ...scene, props, emit, view, canvasRef, layoutMode, setLayoutMode, announcement, steps, stepIndex, stepTotal, foldedCount, stepNumber,
  stepCounter, busy, progressDetail, progressPercent, stackNumber, positionLabel, actionLabel, actionDisabled, emptyLine, emptyDetail,
  primaryAction, compactTitle, compactSummary, compactDirectory, activateCompactCard, anchorOf, isExpanded, diffFor,
  openFullDiff, pathFor, focusNode, firstStepForStack, goToStep, stackForStep,
  adjacentStackOrdinal, stepFrom, stepDisabled, fileStartIndexes, nextStep, previousStep, nextFile,
  previousFile, toggleExpanded, onNodeKeydown, unfold, chooseDensity, selectNode, selectFile,
  markCurrentRead, selectedFileId, foldedSectionIds, olderSections, changedSections, showOlderSection,
  zoomIn, zoomOut, centerFromMinimap, chooseStack, moveStack, toggleExpandCurrent }
}
