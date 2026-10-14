<script setup lang="ts">
import { computed } from 'vue'

import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import GcReviewPlanFileRow from '@/components/molecules/GcReviewPlanFileRow.vue'
import GcReviewNodeCard from '@/components/organisms/GcReviewNodeCard.vue'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { expansionNodeKey } from '@/composables/useReviewDensity'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'
import { reviewLineCoverageLabel } from '@/constants/reviewAnalysis'
import type {
  FileHotspot,
  ReviewAnalysisScope,
  ReviewAnchor,
  ReviewBranch,
  ReviewFile,
  ReviewNodeId,
  ReviewSection,
  SetReviewNodeExpandedRequest,
} from '@/types/generated/bindings'
interface OrderedSection {
  section: ReviewSection
  level: number
  branch: ReviewBranch | null
}

const marks = useReviewMarksStore()
const props = withDefaults(defineProps<{
  file: ReviewFile
  hotspot?: FileHotspot
  scope: ReviewAnalysisScope
  sections: readonly ReviewSection[]
  foldGroups?: readonly ReviewFoldGroup[]
  expandedNodeKeys?: ReadonlySet<string>
  selectedAnchor?: ReviewAnchor | null
  showSections?: boolean
  sectionsOnly?: boolean
}>(), { foldGroups: () => [], expandedNodeKeys: () => new Set(), selectedAnchor: null, showSections: true, sectionsOnly: false })

const emit = defineEmits<{
  selectAnchor: [anchor: ReviewAnchor]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  unfold: [group: ReviewFoldGroup]
}>()

function nodeIsExpanded(nodeId: ReviewNodeId): boolean {
  return props.expandedNodeKeys.has(expansionNodeKey(nodeId))
}

const fileNode = computed<ReviewNodeId>(() => ({ kind: 'file', fileId: props.file.id }))
const fileMarkStatus = computed(() => marks.status(fileNode.value))
const expanded = computed(() => nodeIsExpanded(fileNode.value))
const unavailable = computed(() => reviewLineCoverageLabel(props.file.lineCoverage))

const orderedSections = computed<readonly OrderedSection[]>(() => {
  const tree = props.file.sectionTree
  if (tree === null) return []
  const visibleIds = new Set(props.sections.map((section) => section.id))
  const byId = new Map(props.sections.map((section) => [section.id, section]))
  const children = new Map<string, ReviewBranch[]>()
  const parentOf = new Map<string, ReviewBranch>()
  for (const branch of tree.branches) {
    if (!visibleIds.has(branch.parentId) || !visibleIds.has(branch.childId)) continue
    const current = children.get(branch.parentId) ?? []
    current.push(branch)
    children.set(branch.parentId, current)
    parentOf.set(branch.childId, branch)
  }
  for (const branches of children.values()) branches.sort((left, right) => left.order - right.order)
  const result: OrderedSection[] = []
  const visit = (section: ReviewSection, level: number, branch: ReviewBranch | null): void => {
    result.push({ section, level, branch })
    for (const child of children.get(section.id) ?? []) {
      const next = byId.get(child.childId)
      if (next !== undefined) visit(next, level + 1, child)
    }
  }
  for (const section of props.sections) {
    if (parentOf.has(section.id)) continue
    visit(section, 0, null)
  }
  return result
})

function sectionNode(section: ReviewSection): ReviewNodeId {
  return { kind: 'section', fileId: props.file.id, sectionId: section.id }
}

function toggle(nodeId: ReviewNodeId): void {
  emit('setNodeExpanded', { scope: props.scope, nodeId, expanded: !nodeIsExpanded(nodeId) })
}
</script>

<template>
  <article :data-review-analysis-file="sectionsOnly ? undefined : file.path" class="review-analysis-file" :data-review-mark="fileMarkStatus" :data-review-priority="file.reviewPriority">
    <GcReviewPlanFileRow v-if="!sectionsOnly" :file="file" :hotspot="hotspot" :expanded="expanded" @toggle="toggle(fileNode)" />
    <p v-if="unavailable" class="review-analysis-unavailable" role="status">{{ unavailable }}</p>
    <div v-if="showSections && expanded && !unavailable" class="review-analysis-sections">
      <p class="review-analysis-file-explanation">{{ file.explanation }}</p>
      <ol v-if="orderedSections.length" class="review-analysis-section-list">
        <li
          v-for="entry in orderedSections"
          :key="entry.section.id"
          :style="{ '--review-section-level': entry.level }"
          :data-review-level="entry.level"
          class="review-analysis-section"
        >
          <p
            v-if="entry.branch !== null"
            :data-review-section-transition="entry.section.id"
            class="review-analysis-transition"
          >{{ entry.branch.explanation }}</p>
          <GcReviewNodeCard
            :path="file.path"
            :file-id="file.id"
            :section="entry.section"
            :expanded="nodeIsExpanded(sectionNode(entry.section))"
            :selected-anchor="selectedAnchor"
            @toggle="toggle(sectionNode(entry.section))"
            @select-anchor="emit('selectAnchor', $event)"
         />
        </li>
      </ol>
      <div v-if="foldGroups.length" class="review-analysis-folds">
        <GcReviewFoldCard
          v-for="group in foldGroups"
          :key="group.id"
          :group="group"
          @unfold="emit('unfold', $event)"
       />
      </div>
    </div>
  </article>
</template>

<style scoped>
.review-analysis-file[data-review-mark="reviewed"] { border-color: var(--gc-ac); }
.review-analysis-file[data-review-mark="olderHead"] { opacity: var(--gc-review-visited-opacity); }
.review-analysis-file { border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.review-analysis-unavailable { padding: var(--gc-size-6) var(--gc-size-12); color: var(--gc-amber); font-size: var(--gc-size-11); }
.review-analysis-sections { padding-bottom: var(--gc-size-8); }
.review-analysis-file-explanation { padding: var(--gc-size-6) var(--gc-size-12); color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
.review-analysis-section-list { display: grid; gap: var(--gc-size-6); padding: 0 var(--gc-size-10); }
.review-analysis-section { position: relative; margin-left: calc(var(--review-section-level) * var(--gc-size-12)); }
.review-analysis-section:not([data-review-level='0'])::before {
  position: absolute;
  top: 0;
  bottom: 50%;
  left: calc(var(--gc-size-7) * -1);
  border-left: var(--gc-size-1) solid var(--gc-review-edge);
  content: '';
}
.review-analysis-transition { padding: var(--gc-size-5) var(--gc-size-2) var(--gc-size-3); color: var(--gc-tx3); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-analysis-folds { display: grid; gap: var(--gc-size-5); padding: var(--gc-size-8) var(--gc-size-10) 0; }
</style>
