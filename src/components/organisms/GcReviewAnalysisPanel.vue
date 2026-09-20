<script setup lang="ts">
import { computed } from 'vue'

import GcReviewAnalysisFileTree from '@/components/molecules/GcReviewAnalysisFileTree.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { REVIEW_ANALYSIS_COPY as copy, REVIEW_DENSITY_OPTIONS } from '@/constants/reviewAnalysis'
import type {
  ReviewAnalysis,
  ReviewAnchor,
  ReviewBranch,
  ReviewDensity,
  ReviewFile,
  ReviewNodeId,
  ReviewStack,
  ReviewStackTree,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
} from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  analysis: ReviewAnalysis | null
  density: ReviewDensity
  expandedNodes?: readonly ReviewNodeId[]
  error?: string | null
  loading?: boolean
  analyzing?: boolean
}>(), { expandedNodes: () => [], error: null, loading: false, analyzing: false })

const emit = defineEmits<{
  selectAnchor: [anchor: ReviewAnchor]
  selectStack: [stack: ReviewStack]
  setDensity: [request: SetReviewDensityRequest]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  analyze: []
}>()

const confidence = computed(() => props.analysis?.confidence === null || props.analysis?.confidence === undefined
  ? null
  : `${Math.round(props.analysis.confidence * 100)}%`)
const panelTitle = computed(() => props.analysis?.intent ?? (props.error === null ? copy.noPlanTitle : copy.unavailableTitle))

interface OrderedFile {
  file: ReviewFile
  level: number
  branch: ReviewBranch | null
}

interface StackFileGroup {
  stack: ReviewStack
  files: readonly OrderedFile[]
}

function orderedFiles(stack: ReviewStack, tree: ReviewStackTree | undefined, files: readonly ReviewFile[]): readonly OrderedFile[] {
  const filesById = new Map(files.map((file) => [file.id, file]))
  const branches = tree?.tree.branches ?? []
  const children = new Map<string, typeof branches>()
  for (const branch of branches) {
    const current = children.get(branch.parentId) ?? []
    current.push(branch)
    children.set(branch.parentId, current)
  }
  for (const siblings of children.values()) siblings.sort((left, right) => left.order - right.order)
  const childrenIds = new Set(branches.map((branch) => branch.childId))
  const roots = stack.fileIds.filter((fileId) => !childrenIds.has(fileId))
  const result: OrderedFile[] = []
  const visit = (fileId: string, level: number, branch: ReviewBranch | null): void => {
    const file = filesById.get(fileId)
    if (file === undefined) return
    result.push({ file, level, branch })
    for (const branch of children.get(fileId) ?? []) visit(branch.childId, level + 1, branch)
  }
  roots.forEach((fileId) => visit(fileId, 0, null))
  return result
}

const stackFileGroups = computed<readonly StackFileGroup[]>(() => {
  const analysis = props.analysis
  if (analysis === null) return []
  const treeByStackId = new Map(analysis.fileTree.map((tree) => [tree.stackId, tree]))
  return analysis.stacks.map((stack) => ({
    stack,
    files: orderedFiles(stack, treeByStackId.get(stack.id), analysis.files),
  }))
})

function chooseDensity(density: ReviewDensity): void {
  if (props.analysis === null || density === props.density) return
  emit('setDensity', { providerAccountId: props.analysis.scope.providerAccountId, density })
}
</script>

<template>
  <aside class="review-analysis-panel" aria-label="Review plan">
    <header class="review-analysis-header">
      <div>
        <p class="review-analysis-kicker">{{ copy.title }}</p>
        <h2>{{ panelTitle }}</h2>
      </div>
      <div class="review-analysis-density" role="group" :aria-label="copy.density">
        <button
          v-for="option in REVIEW_DENSITY_OPTIONS"
          :key="option.value"
          type="button"
          :data-review-density="option.value"
          :aria-pressed="density === option.value"
          :title="option.detail"
          :class="density === option.value ? 'active' : ''"
          @click="chooseDensity(option.value)"
        >{{ option.label }}</button>
      </div>
    </header>
    <p v-if="error" class="review-analysis-error" role="alert">{{ error }}</p>
    <div v-else-if="loading || analyzing" class="review-analysis-empty" role="status">
      <p>{{ analyzing ? copy.analyzing : copy.loading }}</p>
    </div>
    <div v-else-if="analysis === null" class="review-analysis-empty">
      <p>{{ copy.noPlanBody }}</p>
      <GcButton variant="primary" @click="emit('analyze')">{{ copy.analyze }}</GcButton>
    </div>
    <template v-else>
      <section class="review-analysis-intent">
        <p class="review-analysis-label">{{ copy.intent }}</p>
        <p>{{ analysis.summary }}</p>
        <p v-if="confidence !== null" class="review-analysis-confidence">{{ copy.confidence }}: {{ confidence }}</p>
      </section>
      <section class="review-analysis-files" :aria-label="copy.files">
        <p class="review-analysis-label">{{ copy.stacks }}</p>
        <div v-for="group in stackFileGroups" :key="group.stack.id" class="review-analysis-stack-group">
          <button
            type="button"
            :data-review-stack="group.stack.id"
            class="review-analysis-stack"
            @click="emit('selectStack', group.stack)"
          >
            <span>{{ group.stack.title }}</span>
            <small>{{ group.stack.explanation }}</small>
          </button>
          <div class="review-analysis-stack-files">
            <template v-for="entry in group.files" :key="entry.file.id">
              <p v-if="entry.branch !== null" :data-review-file-transition="entry.file.id" :style="{ marginLeft: `${entry.level * 12}px` }" class="review-analysis-transition">{{ entry.branch.explanation }}</p>
              <GcReviewAnalysisFileTree
                :file="entry.file"
                :scope="analysis.scope"
                :expanded-nodes="expandedNodes"
                :style="{ marginLeft: `${entry.level * 12}px` }"
                @select-anchor="emit('selectAnchor', $event)"
                @set-node-expanded="emit('setNodeExpanded', $event)"
              />
            </template>
          </div>
        </div>
      </section>
    </template>
  </aside>
</template>

<style scoped>
.review-analysis-panel { display: flex; min-width: var(--gc-size-260); max-width: var(--gc-size-392); flex-direction: column; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); color: var(--gc-tx); overflow: hidden; }
.review-analysis-header { display: flex; align-items: flex-start; justify-content: space-between; gap: var(--gc-size-10); padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); background: linear-gradient(120deg, var(--gc-panel), var(--gc-elev)); }
.review-analysis-kicker, .review-analysis-label { color: var(--gc-tx3); font-size: var(--gc-size-10); font-weight: 600; letter-spacing: var(--gc-section-tracking); text-transform: uppercase; }
h2 { margin-top: var(--gc-size-4); font-size: var(--gc-size-14); font-weight: 650; line-height: var(--gc-line-identity); }
.review-analysis-density { display: flex; flex: none; overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-5); }
.review-analysis-density button { min-width: var(--gc-size-30); border-right: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-4) var(--gc-size-5); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.review-analysis-density button:last-child { border-right: 0; }
.review-analysis-density button.active { background: var(--gc-acbg); color: var(--gc-ac2); }
.review-analysis-density button:focus-visible, .review-analysis-stack:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-1) * -1); }
.review-analysis-intent, .review-analysis-files { padding: var(--gc-size-10) var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.review-analysis-intent > p:not(.review-analysis-label) { margin-top: var(--gc-size-5); color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
.review-analysis-confidence { color: var(--gc-tx3) !important; }
.review-analysis-stack-group { margin-top: var(--gc-size-7); }
.review-analysis-stack { display: grid; gap: var(--gc-size-3); width: 100%; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-5); background: var(--gc-panel); padding: var(--gc-size-7) var(--gc-size-8); text-align: left; }
.review-analysis-stack:hover { border-color: var(--gc-ac); background: var(--gc-acbg); }
.review-analysis-stack span { color: var(--gc-tx); font-size: var(--gc-size-11_5); font-weight: 600; }
.review-analysis-stack small { color: var(--gc-tx3); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-analysis-files { padding: var(--gc-size-10) 0 0; border-bottom: 0; }
.review-analysis-files > .review-analysis-label, .review-analysis-stack-group { display: block; margin-right: var(--gc-size-12); margin-left: var(--gc-size-12); }
.review-analysis-stack-files { margin-top: var(--gc-size-5); overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd2); border-radius: var(--gc-size-5); }
.review-analysis-transition { padding: var(--gc-size-6) var(--gc-size-8) var(--gc-size-2); color: var(--gc-tx3); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-analysis-empty, .review-analysis-error { padding: var(--gc-size-12); color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
.review-analysis-error { color: var(--gc-red); }
@media (max-width: 760px) { .review-analysis-panel { min-width: 0; max-width: none; width: 100%; } }
</style>
