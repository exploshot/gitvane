<script setup lang="ts">
import { computed } from 'vue'
import GcReviewKindBadge from '@/components/atoms/GcReviewKindBadge.vue'
import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import { buildReviewConstellation, reviewCanvasSectionNodeId } from '@/composables/useReviewConstellationLayout'
import { REVIEW_DETAIL_PANE_COPY as copy, REVIEW_ROLE_LABELS, REVIEW_SIGNAL_LABELS, REVIEW_RELATION_LABELS } from '@/constants/reviewDetailPane'
import type { ReviewAnalysis, ReviewNodeId } from '@/types/generated/bindings'

const props = defineProps<{ analysis: ReviewAnalysis; nodeId: ReviewNodeId }>()
const emit = defineEmits<{ selectNode: [node: ReviewNodeId] }>()
const file = computed(() => {
  const selectedFile = props.analysis.files.find(file => file.id === props.nodeId.fileId)
  if (selectedFile === undefined) throw new Error(`Missing review file ${props.nodeId.fileId}`)
  return selectedFile
})
const section = computed(() => {
  const node = props.nodeId
  if (node.kind === 'file') return undefined
  const selectedSection = file.value.sectionTree?.sections.find(section => section.id === node.sectionId)
  if (selectedSection === undefined) throw new Error(`Missing review section ${node.sectionId}`)
  return selectedSection
})
const selected = computed(() => section.value ?? file.value)
const constellation = computed(() => buildReviewConstellation(
  props.analysis,
  props.analysis.files,
  new Map(props.analysis.files.map(file => [file.id, file.sectionTree?.sections ?? []])),
  [],
  null,
))
function canvasNode(id: string): ReviewNodeId {
  const card = constellation.value.cards.get(id)
  if (card === undefined || card.kind === 'fold') throw new Error(`Missing review card ${id}`)
  return card.kind === 'file' ? { kind: 'file', fileId: card.file.id }
    : { kind: 'section', fileId: card.fileId, sectionId: card.section.id }
}
function representativeId(node: ReviewNodeId): string {
  if (node.kind === 'section') return reviewCanvasSectionNodeId(node.fileId, node.sectionId)
  const representative = constellation.value.fileNodeIds.find(id => canvasNode(id).fileId === node.fileId)
  if (representative === undefined) throw new Error(`Missing review file ${node.fileId}`)
  return representative
}
const selectedId = computed(() => representativeId(props.nodeId))
const edges = computed(() => constellation.value.nodes.flatMap(node => node.parentId === null ? [] : [{
  parent: canvasNode(node.parentId), child: canvasNode(node.id), order: node.order, explanation: node.explanation,
}]))
const parent = computed(() => edges.value.find(edge => representativeId(edge.child) === selectedId.value))
const children = computed(() => edges.value.filter(edge => representativeId(edge.parent) === selectedId.value).sort((left, right) => left.order - right.order))
function title(node: ReviewNodeId): string {
  const target = props.analysis.files.find(file => file.id === node.fileId)
  if (target === undefined) throw new Error(`Missing review file ${node.fileId}`)
  if (node.kind === 'file') return target.path
  const targetSection = target.sectionTree?.sections.find(section => section.id === node.sectionId)
  if (targetSection === undefined) throw new Error(`Missing review section ${node.sectionId}`)
  return targetSection.title
}
const relations = computed(() => props.analysis.relations.flatMap(relation => {
  const from = representativeId(relation.fromNodeId)
  const to = representativeId(relation.toNodeId)
  if (from === to) return []
  if (from === selectedId.value) return [{ relation, target: canvasNode(to) }]
  if (to === selectedId.value) return [{ relation, target: canvasNode(from) }]
  return []
}))
const signals = computed(() => selected.value?.ranking.scoreBreakdown.filter(signal => signal.value.kind === 'available') ?? [])
</script>

<template>
  <div v-if="selected && file" class="review-section-context" data-review-section-context>
    <div class="review-section-badges"><GcReviewKindBadge :kind="selected.changeKind" /><GcReviewPriorityBadge :priority="selected.reviewPriority" /></div>
    <h2>{{ section?.title ?? file.path }}</h2>
    <p class="review-section-path">{{ file.path }}<template v-for="range in section?.changedLineRanges ?? []" :key="`${range.side}:${range.lineStart}:${range.lineEnd}`">:{{ copy.lineRange(range.lineStart, range.lineEnd) }}</template></p>
    <section><h3>{{ copy.why }}</h3><p>{{ selected.explanation }}</p></section>
    <section>
      <h3>{{ copy.reachedFrom }}</h3>
      <template v-if="parent"><button type="button" @click="emit('selectNode', parent.parent)">{{ title(parent.parent) }}</button><p>{{ parent.explanation }}</p></template>
      <p v-else>{{ copy.root }}</p>
    </section>
    <section v-if="children.length">
      <h3>{{ copy.leadsTo }}</h3>
      <div v-for="child in children" :key="JSON.stringify(child.child)"><button type="button" @click="emit('selectNode', child.child)">{{ title(child.child) }}</button><p>{{ child.explanation }}</p></div>
    </section>
    <section><h3>{{ copy.ranking }}</h3><p>{{ copy.role }} <b>{{ REVIEW_ROLE_LABELS[selected.ranking.role] }}</b> · {{ copy.order }} <b>{{ selected.ranking.orderRank + 1 }}</b></p><ul v-if="signals.length"><li v-for="signal in signals" :key="signal.signal">{{ REVIEW_SIGNAL_LABELS[signal.signal] }}: {{ signal.contribution }}</li></ul></section>
    <section v-if="relations.length"><h3>{{ copy.relations }}</h3><button v-for="(entry, index) in relations" :key="index" type="button" @click="emit('selectNode', entry.target)">{{ REVIEW_RELATION_LABELS[entry.relation.kind] }} · {{ title(entry.target) }}</button></section>
  </div>
</template>

<style scoped>
.review-section-context { flex: none; padding: var(--gc-size-16); color: var(--gc-tx2); font-size: var(--gc-size-12); line-height: var(--gc-line-body); }
.review-section-badges { display: flex; gap: var(--gc-size-8); }
h2 { margin-top: var(--gc-size-12); color: var(--gc-tx); font-size: var(--gc-size-16); font-weight: 600; }
.review-section-path { font-family: var(--gc-font-mono); overflow-wrap: anywhere; }
section { margin-top: var(--gc-size-16); padding-top: var(--gc-size-12); border-top: var(--gc-size-1) solid var(--gc-bd); }
h3 { margin-bottom: var(--gc-size-6); color: var(--gc-tx3); font-size: var(--gc-size-11); text-transform: uppercase; letter-spacing: var(--gc-size-1); }
button { display: block; text-align: left; color: var(--gc-ac2); padding-block: var(--gc-size-4); }
button:hover { text-decoration: underline; }
ul { display: flex; flex-wrap: wrap; gap: var(--gc-size-6); padding-top: var(--gc-size-8); }
li { background: var(--gc-panel); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-2) var(--gc-size-6); }
</style>
