<script setup lang="ts">
import { computed } from 'vue'

import {
  REVIEW_ANALYSIS_COPY as copy,
  REVIEW_CHANGE_KIND_LABELS,
  REVIEW_PRIORITY_LABELS,
  reviewLineCoverageLabel,
} from '@/constants/reviewAnalysis'
import type {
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

const props = withDefaults(defineProps<{
  file: ReviewFile
  scope: ReviewAnalysisScope
  expandedNodes?: readonly ReviewNodeId[]
}>(), { expandedNodes: () => [] })

const emit = defineEmits<{
  selectAnchor: [anchor: ReviewAnchor]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
}>()

function nodeIsExpanded(nodeId: ReviewNodeId): boolean {
  if (nodeId.kind === 'file') {
    return props.expandedNodes.some((candidate) => candidate.kind === 'file'
      && candidate.fileId === nodeId.fileId)
  }
  return props.expandedNodes.some((candidate) => candidate.kind === 'section'
    && candidate.fileId === nodeId.fileId
    && candidate.sectionId === nodeId.sectionId)
}

const fileNode = computed<ReviewNodeId>(() => ({ kind: 'file', fileId: props.file.id }))
const expanded = computed(() => nodeIsExpanded(fileNode.value))
const unavailable = computed(() => reviewLineCoverageLabel(props.file.lineCoverage))

const orderedSections = computed<readonly OrderedSection[]>(() => {
  const tree = props.file.sectionTree
  if (tree === null) return []
  const byId = new Map(tree.sections.map((section) => [section.id, section]))
  const children = new Map<string, typeof tree.branches>()
  for (const branch of tree.branches) {
    const current = children.get(branch.parentId) ?? []
    current.push(branch)
    children.set(branch.parentId, current)
  }
  for (const branches of children.values()) branches.sort((left, right) => left.order - right.order)
  const childrenIds = new Set(tree.branches.map((branch) => branch.childId))
  const roots = tree.sections.filter((section) => !childrenIds.has(section.id))
  const result: OrderedSection[] = []
  const visit = (section: ReviewSection, level: number, branch: ReviewBranch | null): void => {
    result.push({ section, level, branch })
    for (const branch of children.get(section.id) ?? []) {
      const child = byId.get(branch.childId)
      if (child !== undefined) visit(child, level + 1, branch)
    }
  }
  roots.forEach((section) => visit(section, 0, null))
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
  <article :data-review-analysis-file="file.path" class="review-analysis-file">
    <header class="review-analysis-file-header">
      <button
        type="button"
        class="review-analysis-disclosure"
        :aria-expanded="expanded"
        :aria-label="copy.toggleFile(file.path, expanded)"
        @click="toggle(fileNode)"
      >
        <span aria-hidden="true">{{ expanded ? '⌄' : '›' }}</span>
      </button>
      <div class="review-analysis-file-copy">
        <span class="review-analysis-file-path" :title="file.path">{{ file.path }}</span>
        <span v-if="file.previousPath" class="review-analysis-file-previous">from {{ file.previousPath }}</span>
      </div>
      <span class="review-analysis-priority" :data-review-priority="file.reviewPriority">{{ REVIEW_PRIORITY_LABELS[file.reviewPriority] }}</span>
    </header>
    <p v-if="unavailable" class="review-analysis-unavailable" role="status">{{ unavailable }}</p>
    <div v-else-if="expanded" class="review-analysis-sections">
      <p class="review-analysis-file-explanation">{{ file.explanation }}</p>
      <ol v-if="orderedSections.length" class="review-analysis-section-list">
        <li v-for="entry in orderedSections" :key="entry.section.id" :style="{ '--review-section-level': entry.level }" class="review-analysis-section">
          <p v-if="entry.branch !== null" :data-review-section-transition="entry.section.id" class="review-analysis-transition">{{ entry.branch.explanation }}</p>
          <div class="review-analysis-section-header">
            <button
              type="button"
              class="review-analysis-disclosure"
              :aria-expanded="nodeIsExpanded(sectionNode(entry.section))"
              :aria-label="copy.toggleSection(entry.section.title, nodeIsExpanded(sectionNode(entry.section)))"
              @click="toggle(sectionNode(entry.section))"
            >
              <span aria-hidden="true">{{ nodeIsExpanded(sectionNode(entry.section)) ? '⌄' : '›' }}</span>
            </button>
            <div class="review-analysis-section-copy">
              <span class="review-analysis-section-title">{{ entry.section.title }}</span>
              <span class="review-analysis-section-meta">{{ REVIEW_CHANGE_KIND_LABELS[entry.section.changeKind] }} · {{ REVIEW_PRIORITY_LABELS[entry.section.reviewPriority] }}</span>
            </div>
          </div>
          <div v-if="nodeIsExpanded(sectionNode(entry.section))" class="review-analysis-question">
            <p>{{ entry.section.explanation }}</p>
            <div class="review-analysis-anchor-list" :aria-label="copy.sectionAnchors(entry.section.changedLineRanges.length)">
              <button
                v-for="anchor in entry.section.changedLineRanges"
                :key="`${anchor.side}:${anchor.lineStart}:${anchor.lineEnd}`"
                type="button"
                class="review-analysis-anchor"
                :aria-label="copy.selectAnchor(anchor.lineStart, anchor.lineEnd)"
                @click="emit('selectAnchor', anchor)"
              >
                {{ anchor.lineStart === anchor.lineEnd ? `L${anchor.lineStart}` : `L${anchor.lineStart}–${anchor.lineEnd}` }}
              </button>
            </div>
          </div>
        </li>
      </ol>
    </div>
  </article>
</template>

<style scoped>
.review-analysis-file { border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.review-analysis-file-header, .review-analysis-section-header { display: flex; align-items: center; gap: var(--gc-size-6); min-width: 0; padding: var(--gc-size-7) var(--gc-size-8); }
.review-analysis-file-header { background: var(--gc-panel); }
.review-analysis-disclosure { display: grid; width: var(--gc-size-18); height: var(--gc-size-18); flex: none; place-items: center; border-radius: var(--gc-size-3); color: var(--gc-tx3); font-size: var(--gc-size-15); line-height: 1; }
.review-analysis-disclosure:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.review-analysis-disclosure:focus-visible, .review-analysis-anchor:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-analysis-file-copy, .review-analysis-section-copy { display: grid; min-width: 0; gap: var(--gc-size-2); }
.review-analysis-file-copy { flex: 1; }
.review-analysis-file-path { overflow: hidden; color: var(--gc-tx); font-family: var(--gc-font-mono); font-size: var(--gc-size-11_5); text-overflow: ellipsis; white-space: nowrap; }
.review-analysis-file-previous, .review-analysis-section-meta { overflow: hidden; color: var(--gc-tx3); font-size: var(--gc-size-10); text-overflow: ellipsis; white-space: nowrap; }
.review-analysis-priority { flex: none; color: var(--gc-ac2); font-size: var(--gc-size-10); font-weight: 600; }
.review-analysis-unavailable { padding: var(--gc-size-6) var(--gc-size-12); color: var(--gc-amber); font-size: var(--gc-size-11); }
.review-analysis-sections { padding-bottom: var(--gc-size-6); }
.review-analysis-file-explanation { padding: var(--gc-size-6) var(--gc-size-12); color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
.review-analysis-section-list { display: grid; gap: var(--gc-size-2); }
.review-analysis-section { margin-left: calc(var(--review-section-level) * var(--gc-size-12)); }
.review-analysis-transition { padding: var(--gc-size-5) var(--gc-size-8) 0 var(--gc-size-32); color: var(--gc-tx3); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-analysis-section-header { padding-top: var(--gc-size-5); padding-bottom: var(--gc-size-5); }
.review-analysis-section-title { color: var(--gc-tx); font-size: var(--gc-size-11_5); font-weight: 600; }
.review-analysis-question { margin: 0 var(--gc-size-8) var(--gc-size-6) var(--gc-size-32); padding: var(--gc-size-7) var(--gc-size-8); border-left: var(--gc-size-2) solid var(--gc-ac); background: var(--gc-acbg); color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
.review-analysis-anchor-list { display: flex; flex-wrap: wrap; gap: var(--gc-size-4); margin-top: var(--gc-size-6); }
.review-analysis-anchor { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-3); background: var(--gc-elev); color: var(--gc-ac2); padding: var(--gc-size-3) var(--gc-size-6); font-family: var(--gc-font-mono); font-size: var(--gc-size-10_5); }
.review-analysis-anchor:hover { border-color: var(--gc-ac); }
</style>
