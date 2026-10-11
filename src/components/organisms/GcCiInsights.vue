<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { onBeforeUnmount, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { CiInsightsApiError, getCiInsights } from '@/api/ciInsights'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { CI_INSIGHTS_COPY as copy } from '@/constants/ciInsights'
import { REMOTE_SESSION_ERROR_CODES, REPOSITORY_GONE_ERROR_CODES } from '@/constants/repositoryRefresh'
import type { CiInsights, ProviderRepository } from '@/types/generated/bindings'

const props = defineProps<{ repository: ProviderRepository | null; number: number; repoPath: string | null }>()
const result = ref<CiInsights>({ kind: 'unavailable', data: { reason: 'repositoryUnavailable' } })
const loading = ref(false)
const failure = ref<{ code: string; message: string } | null>(null)
let generation = 0

useBackgroundStatusTask({
  kind: 'component-progress',
  active: () => loading.value,
  repoPath: () => props.repoPath,
  subject: () => copy.loading,
  identityKey: () => props.repository === null ? null : `${props.repository.connectionId}:${props.repository.remoteId}:${props.number}`,
  failure: () => failure.value?.message ?? (props.repository !== null && result.value.kind === 'unavailable'
    ? copy.unavailable[result.value.data.reason] : null),
})

async function refresh(): Promise<void> {
  const current = ++generation
  const repository = props.repository
  result.value = { kind: 'unavailable', data: { reason: 'repositoryUnavailable' } }
  failure.value = null
  if (repository === null) {
    loading.value = false
    return
  }
  loading.value = true
  try {
    const report = await getCiInsights(repository, props.number)
    if (current === generation) result.value = report
  } catch (error) {
    if (current === generation) {
      if (error instanceof CiInsightsApiError && REPOSITORY_GONE_ERROR_CODES.has(error.ipcError.code)) {
        result.value = { kind: 'unavailable', data: { reason: 'repositoryUnavailable' } }
      } else if (error instanceof CiInsightsApiError && REMOTE_SESSION_ERROR_CODES.has(error.ipcError.code)) {
        result.value = { kind: 'unavailable', data: { reason: 'remoteSession' } }
      } else if (error instanceof CiInsightsApiError) {
        failure.value = error.ipcError
      } else {
        failure.value = { code: 'ipc', message: copy.failed }
      }
    }
  } finally {
    if (current === generation) loading.value = false
  }
}

watch(() => [props.repository?.connectionId, props.repository?.remoteId, props.repository?.fullPath, props.number], () => { void refresh() }, { immediate: true })
onBeforeUnmount(() => { generation += 1 })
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
