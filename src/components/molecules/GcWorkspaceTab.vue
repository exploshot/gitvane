<script setup lang="ts">
import { computed, ref } from 'vue'

import GcAgentCountBadge from '@/components/atoms/GcAgentCountBadge.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRemoteHostChip from '@/components/atoms/GcRemoteHostChip.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { remoteConnectionLabel, remoteConnectionTone } from '@/composables/remoteConnectionPresentation'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { REPOSITORY_COPY } from '@/constants/copy'
import { REMOTE_CONNECTION_PRESENTATION_COPY, WORKSPACE_TAB_REMOTE_FALLBACK_HOST } from '@/constants/remoteConnect'
import type { StatusTone } from '@/constants/shell'
import {
  REPOSITORY_TAB_KIND,
  UNAVAILABLE_TAB_DIM_CLASS,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_ICONS,
  WORKSPACE_TAB_STATUS_LAYOUT_CLASSES,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { WorkspaceTab } from '@/stores/workspace'

const props = defineProps<{ tab: WorkspaceTab; current: boolean }>()
const emit = defineEmits<{ select: []; close: [] }>()

const memberRef = ref<HTMLButtonElement | null>(null)
const connections = useRemoteConnectionsStore()

const showStatus = computed(() => props.tab.kind === REPOSITORY_TAB_KIND)
const repositoryPath = computed<string | null>(() => props.tab.kind === REPOSITORY_TAB_KIND ? props.tab.repoPath : null)
const remote = computed(() => isRemoteRepository(repositoryPath.value))
const record = computed(() => connections.recordFor(repositoryPath.value))
const hostLabel = computed(() => record.value?.host ?? WORKSPACE_TAB_REMOTE_FALLBACK_HOST)
const healthLabel = computed(() => record.value === null ? REMOTE_CONNECTION_PRESENTATION_COPY.disconnected : remoteConnectionLabel(record.value.health))
const healthTone = computed<StatusTone>(() => record.value === null ? 'failed' : remoteConnectionTone(record.value.health))
// see NGG-244: no per-tab agent-count IPC yet - crates/agents is a placeholder.
const agentCount = 0

function focus(): void {
  memberRef.value?.focus()
  memberRef.value?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' })
}

defineExpose({ focus })
</script>

<template>
  <div
    data-ui="workspace-tab"
    :data-tab-id="props.tab.id"
    :class="props.current ? WORKSPACE_TAB_SURFACE_CLASSES.current : WORKSPACE_TAB_SURFACE_CLASSES.inactive"
    class="flex h-full shrink-0 items-stretch border-b-2 pr-[var(--gc-shell-tab-close-inset)]"
  >
    <button
      ref="memberRef"
      type="button"
      data-ui="workspace-tab-member"
      :data-member-id="props.tab.id"
      :aria-current="props.current ? 'true' : undefined"
      :class="{ [UNAVAILABLE_TAB_DIM_CLASS]: !props.tab.available }"
      class="flex h-full min-w-0 items-center gap-[var(--gc-shell-tab-gap)] bg-transparent pl-[var(--gc-shell-tab-padding-x)] pr-[var(--gc-shell-tab-member-padding-x)] text-gc-12 focus-visible:outline focus-visible:outline-ac"
      @click="emit('select')"
    >
      <GcIcon :name="WORKSPACE_TAB_ICONS[props.tab.kind]" size="branch" />
      <span class="min-w-0 truncate">{{ props.tab.label }}</span>
    </button>
    <div v-if="showStatus" data-ui="workspace-tab-status" :class="WORKSPACE_TAB_STATUS_LAYOUT_CLASSES">
      <GcRemoteHostChip v-if="remote" :host="hostLabel" />
      <GcStatusPill v-if="remote" data-ui="workspace-tab-health" :tone="healthTone" :label="healthLabel" />
      <GcStatusPill v-else data-ui="workspace-tab-local" tone="neutral" :label="REPOSITORY_COPY.local" />
      <GcAgentCountBadge :count="agentCount" />
    </div>
    <button
      type="button"
      data-ui="workspace-tab-close"
      :aria-label="WORKSPACE_TAB_COPY.closeTabLabel(props.tab.label)"
      class="flex h-gc-24 w-gc-24 shrink-0 items-center justify-center self-center rounded-gc-4 bg-transparent text-tx3 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac"
      @click="emit('close')"
    >
      <GcIcon name="close" size="tiny" />
    </button>
  </div>
</template>
