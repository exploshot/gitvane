<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { checkDuration, checkFinished, type CheckState, type ReviewCheckGroup } from '@/composables/providerChecks'
import { PROVIDER_CHECK_STATE_ORDER, PROVIDER_COPY as copy } from '@/constants/providers'
import type { IconName } from '@/constants/shell'
import type { ProviderJobLog } from '@/types/generated/bindings'

defineProps<{ group: ReviewCheckGroup; headOid: string; log: { checkId: string | null; log: ProviderJobLog | null; loading: boolean } | null;
  unavailableJobLogs: Readonly<Record<string, true>> }>()
const emit = defineEmits<{ openLog: [checkId: string, jobId: string]; closeLog: [] }>()
const icons: Record<CheckState, IconName> = { failure: 'failed', pending: 'clock', success: 'check', skipped: 'circleDot', cancelled: 'close' }
</script>

<template>
  <details class="check-group" open data-ui="provider-check.group">
    <summary class="check-group-summary">
      <span class="check-group-name" :title="group.name">{{ group.name }}</span>
      <span class="check-count">{{ copy.checkCount(group.rows.length) }}</span>
      <template v-for="state in PROVIDER_CHECK_STATE_ORDER" :key="state">
        <span v-if="group.counts[state] > 0" class="check-count" :class="`check-state-${state}`" :data-state="state">{{ copy.checkStateCount(state, group.counts[state]) }}</span>
      </template>
    </summary>
    <div v-for="row in group.rows" :key="`${row.source}:${row.check.id}`" class="check-entry" data-ui="provider-check.row" :data-state="row.state">
      <div class="check-row">
        <GcIcon :name="icons[row.state]" class="check-state-icon" :class="`check-state-${row.state}`" aria-hidden="true" />
        <span class="check-name" :title="row.check.name">{{ row.check.name }}</span>
        <span class="check-status" :class="`check-state-${row.state}`">{{ row.state }}</span>
        <span v-if="row.check.headOid !== headOid" class="check-outdated">{{ copy.outdated }}</span>
        <span class="check-duration">{{ checkDuration(row.check) }}</span>
        <time class="check-finished" :datetime="row.check.completedAt ?? undefined" :title="row.check.completedAt ?? undefined">{{ checkFinished(row.check) }}</time>
        <div class="check-actions">
          <GcIconButton v-if="row.jobId !== null" icon="listOrdered"
            :label="unavailableJobLogs[row.jobId] === true ? copy.jobLogUnavailable : copy.openJobLog"
            :disabled="log?.loading === true || unavailableJobLogs[row.jobId] === true"
            data-ui="provider-check.open-log" @click="emit('openLog', row.check.id, row.jobId)" />
          <GcTooltip v-if="row.check.webUrl" :text="copy.openProvider">
            <a :href="row.check.webUrl" target="_blank" rel="noopener noreferrer" :aria-label="copy.openProvider" class="check-link">
              <GcIcon name="externalLink" size="branch" aria-hidden="true" />
            </a>
          </GcTooltip>
        </div>
      </div>
      <div v-if="row.source === 'check' && log?.checkId === row.check.id" class="check-log" data-ui="provider-check.log">
        <GcIconButton icon="close" :label="copy.closeJobLog" @click="emit('closeLog')" />
        <pre v-if="log.log" data-ui="provider-check.log-text">{{ log.log.lines.map(line => line.text).join('\n') }}</pre>
      </div>
    </div>
  </details>
</template>

<style scoped>
.check-group { min-width: 0; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); }
.check-group-summary { display: flex; min-width: 0; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8) var(--gc-size-12); cursor: pointer; background: var(--gc-elev); font-size: var(--gc-size-12); }
.check-group-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
.check-count { flex: none; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.check-entry { border-top: var(--gc-size-1) solid var(--gc-bd); }
.check-row { display: flex; min-width: 0; height: var(--gc-size-32); align-items: center; gap: var(--gc-size-8); padding: 0 var(--gc-size-12); font-size: var(--gc-size-12); }
.check-state-icon { flex: none; width: var(--gc-size-16); height: var(--gc-size-16); }
.check-name { min-width: 0; flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.check-status, .check-duration, .check-finished, .check-outdated { flex: none; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.check-duration { width: var(--gc-size-72); text-align: right; }
.check-finished { width: var(--gc-size-180); text-align: right; }
.check-actions { display: flex; flex: none; width: var(--gc-size-64); align-items: center; justify-content: flex-end; gap: var(--gc-size-4); }
.check-link { display: inline-flex; width: var(--gc-size-24); height: var(--gc-size-24); align-items: center; justify-content: center; border-radius: var(--gc-size-4); color: var(--gc-tx2); }
.check-link:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.check-state-failure { color: var(--gc-red); }
.check-state-pending { color: var(--gc-ac); }
.check-state-success { color: var(--gc-green); }
.check-state-skipped, .check-state-cancelled { color: var(--gc-tx3); }
.check-log { min-width: 0; padding: var(--gc-size-8) var(--gc-size-12); border-top: var(--gc-size-1) solid var(--gc-bd); }
.check-log pre { margin: 0; overflow-x: auto; white-space: pre; font: var(--gc-size-11) var(--gc-font-mono); }
</style>
