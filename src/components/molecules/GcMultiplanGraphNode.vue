<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { MULTIPLAN_GRAPH_CI, MULTIPLAN_GRAPH_COPY, MULTIPLAN_GRAPH_STATUS } from '@/constants/multiplanGraph'
import { useMultiplanRepositoryKind } from '@/composables/useMultiplanRepositoryKind'
import { MULTIPLAN_UNAVAILABLE_PRESENTATION, multiplanRepositoryLabel } from '@/constants/multiplanRepository'
import type { MultiplanPr } from '@/types/generated/bindings'

const props = defineProps<{
  pr: MultiplanPr
  selected: boolean
  highlighted: boolean
  dimmed: boolean
  questionCount: number
  tabindex: number
}>()

const { kindFor } = useMultiplanRepositoryKind()
const unavailableKind = computed(() => kindFor(props.pr))
const unavailableLabel = computed(() => unavailableKind.value === null ? null
  : MULTIPLAN_GRAPH_COPY.unavailable(multiplanRepositoryLabel(props.pr), MULTIPLAN_UNAVAILABLE_PRESENTATION[unavailableKind.value].label))

defineEmits<{
  select: [id: string]
  focus: [id: string]
  hover: [id: string | null]
  navigate: [event: KeyboardEvent, id: string]
}>()
</script>

<template>
  <GcButton unstyled class="multiplan-graph-node" :data-multiplan-pr="pr.id" :tabindex="tabindex"
    :class="{ 'is-selected': selected, 'is-highlighted': highlighted, 'is-dimmed': dimmed, 'is-merged': pr.status === 'merged', 'is-loose': pr.stackId === null }"
    :aria-pressed="selected" :aria-label="`${pr.key}: ${pr.title}`" :title="pr.title"
    @click="$emit('select', pr.id)" @focus="$emit('focus', pr.id)"
    @mouseenter="$emit('hover', pr.id)" @mouseleave="$emit('hover', null)"
    @keydown="$emit('navigate', $event, pr.id)">
    <span class="multiplan-graph-node__identity"><strong>{{ pr.key }}</strong><span :aria-label="MULTIPLAN_GRAPH_CI[pr.ci].label" :class="`ci-${pr.ci}`">{{ MULTIPLAN_GRAPH_CI[pr.ci].glyph }}</span></span>
    <span class="multiplan-graph-node__title">{{ pr.title }}</span>
    <span class="multiplan-graph-node__state">
      <GcStatusPill :tone="MULTIPLAN_GRAPH_STATUS[pr.status].tone" :label="MULTIPLAN_GRAPH_STATUS[pr.status].label" />
      <GcCountBadge v-if="questionCount > 0" :count="questionCount" tone="accent" :aria-label="MULTIPLAN_GRAPH_COPY.questions(questionCount)" />
      <span v-if="unavailableLabel !== null" class="multiplan-graph-node__unavailable" :aria-label="unavailableLabel" :title="unavailableLabel">{{ MULTIPLAN_GRAPH_CI.flaky.glyph }}</span>
    </span>
  </GcButton>
</template>

<style scoped>
.multiplan-graph-node { display: flex; flex-direction: column; gap: var(--gc-size-5); width: 100%; height: 100%; min-width: 0; padding: var(--gc-size-8) var(--gc-size-10); text-align: left; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-tx); }
.multiplan-graph-node.is-loose { border-style: dashed; }
.multiplan-graph-node.is-merged { border-left: var(--gc-size-3) solid var(--gc-green); }
.multiplan-graph-node.is-selected, .multiplan-graph-node.is-highlighted { border-color: var(--gc-ac2); background: var(--gc-acbg); }
.multiplan-graph-node.is-dimmed { opacity: var(--gc-multiplan-node-dimmed-opacity); }
.multiplan-graph-node__identity, .multiplan-graph-node__state { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-5); width: 100%; font-size: var(--gc-size-10); }
.multiplan-graph-node__identity strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--gc-font-mono); }
.multiplan-graph-node__title { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-11); }
.ci-green { color: var(--gc-green); }
.ci-red { color: var(--gc-red); }
.ci-running { color: var(--gc-ac2); }
.ci-flaky, .multiplan-graph-node__unavailable { color: var(--gc-amber); }
.ci-unknown { color: var(--gc-tx3); }
</style>
