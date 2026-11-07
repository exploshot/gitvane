<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcMultiplanPrRow from '@/components/molecules/GcMultiplanPrRow.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import {
  MULTIPLAN_BUCKET_LABELS, MULTIPLAN_PRESENTATION_COPY as copy, MULTIPLAN_RANK_FIRST,
  multiplanGroupLabel, multiplanPr,
} from '@/constants/multiplanPresentation'
import { multiplanRepositoryLabel } from '@/constants/multiplanRepository'
import type { MultiplanAnalysis, MultiplanBucket, MultiplanPr } from '@/types/generated/bindings'

const props = defineProps<{ analysis: MultiplanAnalysis }>()
const emit = defineEmits<{ 'open-pr': [prId: string]; 'open-graph': [] }>()
const query = defineModel<string>('query', { default: '' })
const total = computed(() => props.analysis.board.reduce((count, group) => count + group.prIds.length, 0))
const groups = computed(() => props.analysis.board.map(group => ({
  bucket: group.bucket,
  prs: group.prIds.map(id => multiplanPr(props.analysis.snapshot, id)).filter(matches),
})))
const matching = computed(() => groups.value.reduce((count, group) => count + group.prs.length, 0))

function matches(pr: MultiplanPr): boolean {
  const search = query.value.trim().toLocaleLowerCase()
  return [pr.key, pr.title, multiplanRepositoryLabel(pr), pr.repository.localPath ?? '', multiplanGroupLabel(props.analysis.snapshot, pr.groupId)]
    .some(value => value.toLocaleLowerCase().includes(search))
}

function bucketTitle(bucket: MultiplanBucket): string {
  const window = props.analysis.snapshot.buildWindow
  if (bucket === 'readyToBuild' && window !== null && window.enabled) return copy.builds(window.localStart)
  return MULTIPLAN_BUCKET_LABELS[bucket]
}
</script>

<template>
  <div class="multiplan-overview" data-ui="multiplan.overview">
    <section class="multiplan-board" data-ui="multiplan.board">
      <GcSectionHeader :title="copy.board" variant="panel">
        <template #actions><GcButton size="sm" data-ui="multiplan.open-graph" @click="emit('open-graph')">{{ copy.dependencies }}</GcButton></template>
      </GcSectionHeader>
      <div class="flex min-w-0 flex-wrap items-center gap-gc-8">
        <GcSearchInput v-model="query" :label="copy.search" :placeholder="copy.search" data-ui="multiplan.search" class="min-w-0 flex-1" />
        <span class="text-gc-11 text-tx3" data-ui="multiplan.match-count">{{ copy.matches(matching, total) }}</span>
      </div>
      <GcEmptyState v-if="matching === 0" icon="pullRequests" :line="total === 0 ? copy.empty : copy.noMatches" />
      <section v-for="group in groups" v-show="group.prs.length > 0" :key="group.bucket" :data-bucket="group.bucket" class="multiplan-board-group">
        <GcSectionHeader :title="bucketTitle(group.bucket)" :count="group.prs.length" variant="eyebrow" class="p-gc-8" />
        <GcMultiplanPrRow v-for="pr in group.prs" :key="pr.id" :pr="pr" :snapshot="analysis.snapshot" :bucket="group.bucket" @open-pr="emit('open-pr', $event)" />
      </section>
    </section>
    <section class="multiplan-next" data-ui="multiplan.next">
      <GcSectionHeader :title="copy.next" :count="analysis.next.length" variant="panel" />
      <GcEmptyState v-if="analysis.next.length === 0" icon="pullRequests" :line="copy.noRanked" />
      <ol v-else class="flex flex-col gap-gc-8">
        <li v-for="(item, index) in analysis.next" :key="item.prId" :data-ranked-pr-id="item.prId" class="multiplan-ranked-pr">
          <div class="flex items-center gap-gc-8 px-gc-8 pt-gc-8 text-gc-11 font-semibold text-tx3">
            <span>{{ index + MULTIPLAN_RANK_FIRST }}</span><span>{{ MULTIPLAN_BUCKET_LABELS[item.bucket] }}</span>
          </div>
          <GcMultiplanPrRow :pr="multiplanPr(analysis.snapshot, item.prId)" :snapshot="analysis.snapshot" :bucket="item.bucket" @open-pr="emit('open-pr', $event)" />
          <div class="flex flex-wrap gap-gc-6 p-gc-8" data-ui="multiplan.rank-reasons">
            <GcStatusPill tone="neutral" :label="copy.unblocks(item.reason.unblockedCount)" />
            <GcStatusPill v-for="key in item.reason.unblockedKeys" :key="key" tone="neutral" :label="key" />
            <GcStatusPill v-if="item.reason.unblockedCount > item.reason.unblockedKeys.length" tone="neutral" :label="copy.extraKeys(item.reason.unblockedCount - item.reason.unblockedKeys.length)" />
            <GcStatusPill tone="neutral" :label="copy.eligible(item.reason.eligibleDescendantCount)" />
            <GcStatusPill tone="neutral" :label="item.reason.size" />
            <GcStatusPill tone="neutral" :label="item.reason.estimatedMinutes === null ? copy.minutesUnknown : copy.minutes(item.reason.estimatedMinutes)" />
            <GcStatusPill tone="neutral" :label="copy.context(item.reason.contextSwitchCost)" />
          </div>
        </li>
      </ol>
    </section>
  </div>
</template>

<style scoped>
.multiplan-overview { display: flex; min-width: 0; flex-wrap: wrap; align-items: flex-start; gap: var(--gc-size-20); padding: var(--gc-size-16); }
.multiplan-board, .multiplan-next { display: flex; min-width: 0; flex-direction: column; gap: var(--gc-size-12); }
.multiplan-board { flex: 2 1 var(--gc-size-392); }
.multiplan-next { flex: 1 1 var(--gc-size-320); }
.multiplan-board-group, .multiplan-ranked-pr { overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); }
</style>
