<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { REVIEW_CHANGE_KIND_GROUPS, REVIEW_CHANGE_KIND_LABELS, REVIEW_KIND_TONES, REVIEW_PRIORITY_LABELS, REVIEW_PRIORITY_TONES } from '@/constants/reviewAnalysis'
import { buildReviewConstellation, reviewCanvasSectionNodeId } from '@/composables/useReviewConstellationLayout'
import { REVIEW_DETAIL_PANE_COPY as copy, REVIEW_ROLE_LABELS, REVIEW_SIGNAL_LABELS, REVIEW_RELATION_LABELS } from '@/constants/reviewDetailPane'
import type { ReviewAnalysis, ReviewNodeId } from '@/types/generated/bindings'

const props = defineProps<{ analysis: ReviewAnalysis; nodeId: ReviewNodeId }>()
const localAnalysis = computed<ReviewAnalysis>(() => {
  const stack = props.analysis.stacks.find(entry => entry.fileIds.includes(props.nodeId.fileId))
  if (stack === undefined) throw new Error(`Missing review file ${props.nodeId.fileId}`)
  const fileIds = new Set(stack.fileIds)
  return {
    ...props.analysis,
    stacks: [stack],
    files: props.analysis.files.filter(file => fileIds.has(file.id)),
    fileTree: props.analysis.fileTree.filter(tree => tree.stackId === stack.id),
    relations: props.analysis.relations.filter(relation => fileIds.has(relation.fromNodeId.fileId) && fileIds.has(relation.toNodeId.fileId)),
  }
})
type ContextEdge = { parent: ReviewNodeId; child: ReviewNodeId; order: number; explanation?: string }
type ContextRelation = { relation: ReviewAnalysis['relations'][number]; target: ReviewNodeId }
const emit = defineEmits<{ selectNode: [node: ReviewNodeId] }>()
const file = computed(() => {
  const selectedFile = localAnalysis.value.files.find(file => file.id === props.nodeId.fileId)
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
  localAnalysis.value,
  localAnalysis.value.files,
  new Map(localAnalysis.value.files.map(file => [file.id, file.sectionTree?.sections ?? []])),
  [],
  null,
))
function canvasNode(id: string): ReviewNodeId {
  const card = constellation.value.cards.get(id)
  if (card === undefined || card.kind === 'fold') throw new Error(`Missing review card ${id}`)
  return card.kind === 'file' ? { kind: 'file', fileId: card.file.id }
    : { kind: 'section', fileId: card.fileId, sectionId: card.section.id }
}
const fileRepresentatives = computed(() => {
  const representatives = new Map<string, string>()
  for (const id of constellation.value.fileNodeIds) {
    const fileId = canvasNode(id).fileId
    if (!representatives.has(fileId)) representatives.set(fileId, id)
  }
  return representatives
})
function representativeId(node: ReviewNodeId): string {
  if (node.kind === 'section') return reviewCanvasSectionNodeId(node.fileId, node.sectionId)
  const representative = fileRepresentatives.value.get(node.fileId)
  if (representative === undefined) throw new Error(`Missing review file ${node.fileId}`)
  return representative
}
function appendTo<T>(index: Map<string, T[]>, id: string, entry: T): void {
  const entries = index.get(id)
  if (entries === undefined) index.set(id, [entry])
  else entries.push(entry)
}
const selectedId = computed(() => representativeId(props.nodeId))
const edgeIndex = computed(() => {
  const parents = new Map<string, ContextEdge>()
  const children = new Map<string, ContextEdge[]>()
  for (const node of constellation.value.nodes) {
    if (node.parentId === null) continue
    const edge = { parent: canvasNode(node.parentId), child: canvasNode(node.id), order: node.order, explanation: node.explanation }
    const childId = representativeId(edge.child)
    if (!parents.has(childId)) parents.set(childId, edge)
    appendTo(children, representativeId(edge.parent), edge)
  }
  return { parents, children }
})
const parent = computed(() => edgeIndex.value.parents.get(selectedId.value))
const children = computed(() => [...edgeIndex.value.children.get(selectedId.value) ?? []].sort((left, right) => left.order - right.order))
function title(node: ReviewNodeId): string {
  const target = props.analysis.files.find(file => file.id === node.fileId)
  if (target === undefined) return node.fileId
  if (node.kind === 'file') return target.path
  const targetSection = target.sectionTree?.sections.find(section => section.id === node.sectionId)
  if (targetSection === undefined) throw new Error(`Missing review section ${node.sectionId}`)
  return targetSection.title
}
const relationIndex = computed(() => {
  const index = new Map<string, ContextRelation[]>()
  const localIds = new Set(localAnalysis.value.files.map(file => file.id))
  function targetNode(node: ReviewNodeId): ReviewNodeId {
    if (localIds.has(node.fileId)) return canvasNode(representativeId(node))
    if (node.kind === 'section') return node
    const file = props.analysis.files.find(file => file.id === node.fileId)
    if (file === undefined) return node
    const section = file.sectionTree?.sections[0]
    return section === undefined ? node : { kind: 'section', fileId: node.fileId, sectionId: section.id }
  }
  for (const relation of props.analysis.relations) {
    const fromLocal = localIds.has(relation.fromNodeId.fileId)
    const toLocal = localIds.has(relation.toNodeId.fileId)
    if (!fromLocal && !toLocal) continue
    if (fromLocal && toLocal && representativeId(relation.fromNodeId) === representativeId(relation.toNodeId)) continue
    if (fromLocal) appendTo(index, representativeId(relation.fromNodeId), { relation, target: targetNode(relation.toNodeId) })
    if (toLocal) appendTo(index, representativeId(relation.toNodeId), { relation, target: targetNode(relation.fromNodeId) })
  }
  return index
})
const relations = computed(() => relationIndex.value.get(selectedId.value) ?? [])
const symbol = computed(() => {
  const reason = selected.value.ranking.orderReason
  if (reason.kind === 'definesSharedSymbol') return reason.symbol
  for (const entry of relations.value) {
    const evidence = entry.relation.evidence
    if (evidence.kind === 'sharedSymbol') return evidence.symbol
  }
  return null
})
const signals = computed(() => selected.value?.ranking.scoreBreakdown.filter(signal => signal.value.kind === 'available') ?? [])
</script>

<template>
  <div v-if="selected && file" class="review-section-context" data-review-section-context>
    <div class="review-section-badges"><GcStatusPill :tone="REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS[selected.changeKind]]" :label="REVIEW_CHANGE_KIND_LABELS[selected.changeKind]" :data-review-kind="selected.changeKind" :data-review-kind-group="REVIEW_CHANGE_KIND_GROUPS[selected.changeKind]" /><GcStatusPill :tone="REVIEW_PRIORITY_TONES[selected.reviewPriority]" :label="REVIEW_PRIORITY_LABELS[selected.reviewPriority]" :data-review-priority="selected.reviewPriority" /></div>
    <GcSectionHeader variant="panel" :title="section?.title ?? file.path" class="mt-gc-12" />
    <p class="review-section-path">{{ file.path }}<template v-for="range in section?.changedLineRanges ?? []" :key="`${range.side}:${range.lineStart}:${range.lineEnd}`">:{{ copy.lineRange(range.lineStart, range.lineEnd) }}</template></p>
    <p v-if="symbol !== null" class="review-section-symbol">{{ copy.symbol }} <code>{{ symbol }}</code></p>
    <section><GcSectionHeader variant="eyebrow" as="h3" :title="copy.why" class="mb-gc-6" /><p>{{ selected.explanation }}</p></section>
    <details class="review-section-route">
      <summary><span class="review-section-route-title">{{ copy.route }}</span><span class="review-section-route-meta">{{ copy.routeSummary(parent ? 1 : 0, children.length, relations.length) }}</span></summary>
      <section>
        <GcSectionHeader variant="eyebrow" as="h3" :title="copy.reachedFrom" class="mb-gc-6" />
        <template v-if="parent"><GcButton unstyled type="button" @click="emit('selectNode', parent.parent)">{{ title(parent.parent) }}</GcButton><p>{{ parent.explanation }}</p></template>
        <p v-else>{{ copy.root }}</p>
      </section>
      <section v-if="children.length">
        <GcSectionHeader variant="eyebrow" as="h3" :title="copy.leadsTo" class="mb-gc-6" />
        <div v-for="child in children" :key="JSON.stringify(child.child)"><GcButton unstyled type="button" @click="emit('selectNode', child.child)">{{ title(child.child) }}</GcButton><p>{{ child.explanation }}</p></div>
      </section>
      <section><GcSectionHeader variant="eyebrow" as="h3" :title="copy.ranking" class="mb-gc-6" /><p>{{ copy.role }} <b>{{ REVIEW_ROLE_LABELS[selected.ranking.role] }}</b> · {{ copy.order }} <b>{{ selected.ranking.orderRank + 1 }}</b></p><ul v-if="signals.length"><li v-for="signal in signals" :key="signal.signal">{{ REVIEW_SIGNAL_LABELS[signal.signal] }}: {{ signal.contribution }}</li></ul></section>
      <section v-if="relations.length"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.relations" class="mb-gc-6" /><GcButton unstyled v-for="(entry, index) in relations" :key="index" type="button" @click="emit('selectNode', entry.target)">{{ REVIEW_RELATION_LABELS[entry.relation.kind] }} · {{ title(entry.target) }}</GcButton></section>
    </details>
  </div>
</template>

<style scoped>
.review-section-context { flex: none; padding: var(--gc-size-16) var(--gc-size-16) var(--gc-size-12); color: var(--gc-tx2); font-size: var(--gc-size-12); line-height: var(--gc-line-body); }
.review-section-badges { display: flex; gap: var(--gc-size-8); }
.review-section-path { font-family: var(--gc-font-mono); overflow-wrap: anywhere; }
.review-section-symbol code { color: var(--gc-tx); font-family: var(--gc-font-mono); overflow-wrap: anywhere; }
section { margin-top: var(--gc-size-12); padding-top: var(--gc-size-12); border-top: var(--gc-size-1) solid var(--gc-bd); }
.review-section-context > section:first-of-type { border-top: none; padding-top: 0; }
.review-section-route { margin-top: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); }
.review-section-route[open] { padding-bottom: var(--gc-size-12); }
.review-section-route > section { margin-inline: var(--gc-size-12); }
summary { display: flex; flex-wrap: wrap; align-items: baseline; gap: var(--gc-size-4) var(--gc-size-8); padding: var(--gc-size-8) var(--gc-size-12); cursor: pointer; list-style: none; }
summary::-webkit-details-marker { display: none; }
summary::before { content: '▸'; color: var(--gc-tx3); }
.review-section-route[open] > summary::before { content: '▾'; }
.review-section-route-title { color: var(--gc-tx); font-weight: 600; }
.review-section-route-meta { color: var(--gc-tx3); font-size: var(--gc-size-11); }
summary:hover .review-section-route-title { color: var(--gc-ac2); }
button { display: block; text-align: left; color: var(--gc-ac2); padding-block: var(--gc-size-4); }
button:hover { text-decoration: underline; }
ul { display: flex; flex-wrap: wrap; gap: var(--gc-size-6); padding-top: var(--gc-size-8); }
li { background: var(--gc-elev); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-2) var(--gc-size-6); }
</style>
