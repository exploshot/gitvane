<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, onBeforeUnmount, useId, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { CI_INSIGHTS_COPY as copy } from '@/constants/ciInsights'
import { useCiInsightsStore } from '@/stores/ciInsights'
import type { ProviderRepository } from '@/types/generated/bindings'

const props = defineProps<{ repository: ProviderRepository | null; number: number; repoPath: string | null }>()
const store = useCiInsightsStore()
const instanceId = useId()
const key = computed(() => props.repository === null ? null
  : JSON.stringify([instanceId, props.repository.connectionId, props.repository.remoteId, props.repository.fullPath, props.number]))
const state = computed(() => key.value === null ? null : store.records[key.value] ?? null)
const result = computed(() => state.value?.result ?? { kind: 'unavailable' as const, data: { reason: 'repositoryUnavailable' as const } })
const loading = computed(() => state.value?.loading ?? false)
const failure = computed(() => state.value?.failure ?? null)

useStoreStatusTask({
  kind: 'component-progress',
  active: () => loading.value,
  repoPath: () => props.repoPath,
  subject: () => copy.loading,
  identityKey: () => props.repository === null ? null : `${props.repository.connectionId}:${props.repository.remoteId}:${props.number}`,
  failure: () => failure.value?.message ?? (props.repository !== null && result.value.kind === 'unavailable'
    ? copy.unavailable[result.value.data.reason] : null),
  publishMessage: false,
})

async function refresh(): Promise<void> {
  const repository = props.repository
  if (repository !== null && key.value !== null) await store.refresh(key.value, repository, props.number)
}

watch(key, (current, previous) => {
  if (previous !== null && previous !== undefined) store.cancel(previous)
  if (current !== null) void refresh()
}, { immediate: true })
onBeforeUnmount(() => { if (key.value !== null) store.cancel(key.value) })
</script>

<template>
  <section class="ci-insights" data-ui="ci-insights">
    <header>
      <GcSectionHeader variant="panel" as="h3" :title="copy.title" />
      <GcButton size="row" :disabled="loading || repository === null" @click="refresh">{{ copy.refresh }}</GcButton>
    </header>
    <template v-if="!loading">
      <div v-if="failure === null && result.kind === 'unavailable'" data-ui="ci-insights.unavailable" />
      <template v-else-if="result.kind === 'ready'">
        <p data-ui="ci-insights.sample">{{ copy.attempts(result.data.observedAttempts) }} · {{ result.data.branch }}</p>
        <GcSectionHeader variant="eyebrow" as="h4" :title="copy.flakyChecks" />
        <table>
          <thead><tr><th>{{ copy.check }}</th><th>{{ copy.flakeRate }}</th><th>{{ copy.observedHeads }}</th></tr></thead>
          <tbody>
            <tr v-for="check in result.data.checks" :key="check.name">
              <th>{{ check.name }}</th><td>{{ check.flakeRatePercent === null ? copy.notEnoughData : copy.percent(check.flakeRatePercent) }}</td><td>{{ check.observedHeads }}</td>
            </tr>
          </tbody>
        </table>
        <GcSectionHeader variant="eyebrow" as="h4" :title="copy.durationTrend" />
        <div v-for="check in result.data.checks" :key="check.name" class="ci-trend">
          <strong>{{ check.name }}</strong>
          <ol v-if="check.durationTrend.length">
            <li v-for="(point, index) in check.durationTrend" :key="`${point.headOid}:${point.completedAtSeconds}:${index}`">
              <time>{{ copy.time(point.completedAtSeconds) }}</time> · {{ copy.seconds(point.durationSeconds) }}
            </li>
          </ol>
          <GcEmptyState v-else icon="clock" :line="copy.noDurations" />
        </div>
        <GcSectionHeader variant="eyebrow" as="h4" :title="copy.slowestJobs" />
        <table v-if="result.data.slowestJobs.length">
          <thead><tr><th>{{ copy.check }}</th><th>{{ copy.duration }}</th></tr></thead>
          <tbody>
            <tr v-for="(job, index) in result.data.slowestJobs" :key="`${job.name}:${job.headOid}:${index}`">
              <th>{{ job.name }}</th><td>{{ copy.seconds(job.durationSeconds) }}</td>
            </tr>
          </tbody>
        </table>
        <GcEmptyState v-else icon="clock" :line="copy.noDurations" />
      </template>
    </template>
  </section>
</template>

<style scoped>
.ci-insights { display: grid; gap: var(--gc-size-10); border-top: var(--gc-size-1) solid var(--gc-bd); padding-block: var(--gc-size-16); }
.ci-insights header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-10); }
.ci-insights table { width: 100%; border-collapse: collapse; font-size: var(--gc-size-12); }
.ci-insights th, .ci-insights td { padding: var(--gc-size-7); text-align: left; border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.ci-trend ol { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); font-size: var(--gc-size-11); }
</style>
