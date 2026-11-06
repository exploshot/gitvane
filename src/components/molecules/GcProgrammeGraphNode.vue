<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { PROGRAMME_GRAPH_CI, PROGRAMME_GRAPH_COPY, PROGRAMME_GRAPH_STATUS } from '@/constants/programmeGraph'
import { useProgrammeRepositoryKind } from '@/composables/useProgrammeRepositoryKind'
import { PROGRAMME_UNAVAILABLE_PRESENTATION, programmeRepositoryLabel } from '@/constants/programmeRepository'
import type { ProgrammePr } from '@/types/generated/bindings'

const props = defineProps<{
  pr: ProgrammePr
  selected: boolean
  highlighted: boolean
  dimmed: boolean
  questionCount: number
  tabindex: number
}>()

const { kindFor } = useProgrammeRepositoryKind()
const unavailableKind = computed(() => kindFor(props.pr))
const unavailableLabel = computed(() => unavailableKind.value === null ? null
  : PROGRAMME_GRAPH_COPY.unavailable(programmeRepositoryLabel(props.pr), PROGRAMME_UNAVAILABLE_PRESENTATION[unavailableKind.value].label))

defineEmits<{
  select: [id: string]
  focus: [id: string]
  hover: [id: string | null]
  navigate: [event: KeyboardEvent, id: string]
}>()
</script>

<template>
  <GcButton unstyled class="programme-graph-node" :data-programme-pr="pr.id" :tabindex="tabindex"
    :class="{ 'is-selected': selected, 'is-highlighted': highlighted, 'is-dimmed': dimmed, 'is-merged': pr.status === 'merged', 'is-loose': pr.stackId === null }"
    :aria-pressed="selected" :aria-label="`${pr.key}: ${pr.title}`" :title="pr.title"
    @click="$emit('select', pr.id)" @focus="$emit('focus', pr.id)"
    @mouseenter="$emit('hover', pr.id)" @mouseleave="$emit('hover', null)"
    @keydown="$emit('navigate', $event, pr.id)">
    <span class="programme-graph-node__identity"><strong>{{ pr.key }}</strong><span :aria-label="PROGRAMME_GRAPH_CI[pr.ci].label" :class="`ci-${pr.ci}`">{{ PROGRAMME_GRAPH_CI[pr.ci].glyph }}</span></span>
    <span class="programme-graph-node__title">{{ pr.title }}</span>
    <span class="programme-graph-node__state">
      <GcStatusPill :tone="PROGRAMME_GRAPH_STATUS[pr.status].tone" :label="PROGRAMME_GRAPH_STATUS[pr.status].label" />
      <GcCountBadge v-if="questionCount > 0" :count="questionCount" tone="accent" :aria-label="PROGRAMME_GRAPH_COPY.questions(questionCount)" />
      <span v-if="unavailableLabel !== null" class="programme-graph-node__unavailable" :aria-label="unavailableLabel" :title="unavailableLabel">{{ PROGRAMME_GRAPH_CI.flaky.glyph }}</span>
    </span>
  </GcButton>
</template>

<style scoped>
.programme-graph-node { display: flex; flex-direction: column; gap: var(--gc-size-5); width: 100%; height: 100%; min-width: 0; padding: var(--gc-size-8) var(--gc-size-10); text-align: left; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-tx); }
.programme-graph-node.is-loose { border-style: dashed; }
.programme-graph-node.is-merged { border-left: var(--gc-size-3) solid var(--gc-green); }
.programme-graph-node.is-selected, .programme-graph-node.is-highlighted { border-color: var(--gc-ac2); background: var(--gc-acbg); }
.programme-graph-node.is-dimmed { opacity: var(--gc-programme-node-dimmed-opacity); }
.programme-graph-node__identity, .programme-graph-node__state { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-5); width: 100%; font-size: var(--gc-size-10); }
.programme-graph-node__identity strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--gc-font-mono); }
.programme-graph-node__title { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-11); }
.ci-green { color: var(--gc-green); }
.ci-red { color: var(--gc-red); }
.ci-running { color: var(--gc-ac2); }
.ci-flaky, .programme-graph-node__unavailable { color: var(--gc-amber); }
.ci-unknown { color: var(--gc-tx3); }
</style>
