<script setup lang="ts">
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { useId } from 'vue'

import { DASHBOARD_ROW_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'

withDefaults(defineProps<{
  path: string
  name: string
  openedAt: string
  openedAtIso: string
  active?: boolean
  disabled?: boolean
  statusTone?: 'clean' | 'changed' | 'conflicted' | 'unknown'
  unavailable?: boolean
  regrant?: boolean
  removable?: boolean
}>(), { active: false, disabled: false, statusTone: 'unknown', unavailable: false, regrant: false, removable: false })

defineEmits<{ open: []; remove: [] }>()

const pathId = useId()
const summaryId = useId()
const statusId = useId()
</script>

<template>
  <GcListRow :full-title="name" as="div" role="group" tabindex="-1" :selected="active" :disabled="disabled" class="repo-row" @click="$emit('open')">
    <GcButton unstyled type="button" :disabled="disabled" :aria-current="active ? 'true' : undefined" :aria-label="`${active ? WORKSPACE_COPY.resume : WORKSPACE_COPY.open}: ${name}`" :aria-describedby="`${pathId} ${summaryId} ${statusId}`" :title="path" class="repo-identity text-left focus-visible:outline focus-visible:outline-ac disabled:cursor-wait" @click.stop="$emit('open')">
      <GcIcon name="folder" size="card" class="shrink-0 text-tx2" />
      <span class="min-w-0 flex-1">
        <span class="flex min-w-0 items-center gap-gc-8"><span class="repo-status-dot" :class="`repo-status-${statusTone}`" aria-hidden="true" /><span class="min-w-0 truncate text-gc-13 font-semibold">{{ name }}</span><GcStatusPill v-if="active" tone="accent" :label="WORKSPACE_COPY.active" /></span>
        <span :id="pathId" :title="path" class="repo-path mt-gc-4 block truncate text-gc-12">{{ path }}</span>
        <span :id="statusId" class="block text-gc-11 text-tx2"><slot name="status" /></span>
      </span>
    </GcButton>
    <span :id="summaryId" class="contents">
      <span v-if="unavailable" class="repo-unavailable text-tx2"><slot name="unavailable" /></span>
      <span v-else class="repo-metric repo-branch">
        <span class="repo-metric-label">{{ DASHBOARD_ROW_COPY.branch }}</span>
        <span class="repo-metric-value"><slot name="branch" /></span>
      </span>
      <span v-if="!unavailable" class="repo-metric repo-changes">
        <span class="repo-metric-label">{{ DASHBOARD_ROW_COPY.changes }}</span>
        <span class="repo-metric-value"><slot name="changes" /></span>
      </span>
      <span v-if="!unavailable" class="repo-metric repo-sync">
        <span class="repo-metric-label">{{ DASHBOARD_ROW_COPY.sync }}</span>
        <span class="repo-metric-value"><slot name="sync" /></span>
      </span>
      <time :datetime="openedAtIso" class="sr-only">{{ DASHBOARD_ROW_COPY.lastOpened(openedAt) }}</time>
    </span>
    <span class="repo-actions">
      <span class="repo-freshness" :title="DASHBOARD_ROW_COPY.lastOpened(openedAt)"><slot name="freshness"><time :datetime="openedAtIso">{{ openedAt }}</time></slot></span>
      <GcButton size="sm" variant="surface" type="button" :disabled="disabled" class="repo-open" @click.stop="$emit('open')">{{ active ? WORKSPACE_COPY.resume : regrant ? WORKSPACE_COPY.reopenRecent : WORKSPACE_COPY.openRecent }}</GcButton>
      <GcMenuButton v-if="removable" :label="`${DASHBOARD_ROW_COPY.moreActions}: ${name}`" :disabled="disabled" trigger-class="repo-overflow" @click.stop>
        <GcIcon name="moreHorizontal" size="control" />
        <template #panel>
          <GcButton unstyled type="button" role="menuitem" class="repo-remove" :aria-label="`${WORKSPACE_COPY.removeRecent}: ${name}`" @click.stop="$emit('remove')">{{ WORKSPACE_COPY.removeRecent }}</GcButton>
        </template>
      </GcMenuButton>
    </span>
  </GcListRow>
</template>

<style scoped>
.repo-row { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)) var(--gc-size-260); gap: var(--gc-size-8) var(--gc-size-16); }
.repo-identity { grid-column: 1 / 3; grid-row: 1; display: flex; align-items: center; gap: var(--gc-size-12); min-width: 0; }
.repo-status-dot { width: var(--gc-size-6); height: var(--gc-size-6); flex: none; border-radius: 50%; background: var(--gc-tx3); }
.repo-status-clean { background: var(--gc-green); }
.repo-status-changed { background: var(--gc-amber); }
.repo-status-conflicted { background: var(--gc-red); }
.repo-path { color: var(--gc-tx2); }
.repo-metric { grid-row: 2; min-width: 0; font-size: var(--gc-size-12); }
.repo-branch { grid-column: 1; }
.repo-changes { grid-column: 2; }
.repo-sync { grid-column: 3; }
.repo-metric-label { display: block; margin-bottom: var(--gc-size-6); color: var(--gc-tx2); font-size: var(--gc-size-11); }
.repo-metric-value { display: flex; min-width: 0; flex-direction: column; align-items: flex-start; gap: var(--gc-size-4); overflow-wrap: anywhere; }
.repo-unavailable { grid-column: 1 / -1; grid-row: 2; font-size: var(--gc-size-12); }
.repo-actions { grid-column: 3; grid-row: 1; display: flex; align-items: center; justify-content: flex-end; gap: var(--gc-size-8); min-width: 0; }
.repo-open { min-width: var(--gc-size-74); }
.repo-freshness { color: var(--gc-tx2); font-size: var(--gc-size-11); text-align: right; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.repo-overflow { width: var(--gc-size-24); height: var(--gc-size-24); border-radius: var(--gc-size-4); }
.repo-overflow:hover { background: var(--gc-elev2); }
.repo-remove { padding: var(--gc-size-6) var(--gc-size-8); white-space: nowrap; font-size: var(--gc-size-12); }

@media (prefers-reduced-motion: reduce) {
  .repo-row, .repo-open { transition: none; }
}

@container recent-repositories (min-width: 52rem) {
  .repo-row { grid-template-columns: var(--gc-dashboard-row-columns); }
  .repo-identity { grid-column: 1; }
  .repo-metric { grid-row: 1; }
  .repo-branch { grid-column: 2; }
  .repo-changes { grid-column: 3; }
  .repo-sync { grid-column: 4; }
  .repo-unavailable { grid-column: 2 / 5; grid-row: 1; }
  .repo-actions { grid-column: 5; }
  .repo-metric-label { position: absolute; width: var(--gc-size-1); height: var(--gc-size-1); overflow: hidden; clip-path: inset(50%); }
}
</style>
