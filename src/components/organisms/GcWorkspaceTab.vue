<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, ref } from 'vue'

import GcAgentCountBadge from '@/components/atoms/GcAgentCountBadge.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRemoteHostChip from '@/components/atoms/GcRemoteHostChip.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { remoteConnectionLabel, remoteConnectionTone } from '@/composables/remoteConnectionPresentation'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { workspaceTabDisplayLabel } from '@/composables/workspaceTabPresentation'
import { REPOSITORY_COPY } from '@/constants/copy'
import { matchesKeyboardShortcut, MOVE_TAB_LEFT_SHORTCUT, MOVE_TAB_RIGHT_SHORTCUT } from '@/constants/keyboardShortcuts'
import { REMOTE_CONNECTION_PRESENTATION_COPY, WORKSPACE_TAB_REMOTE_FALLBACK_HOST } from '@/constants/remoteConnect'
import { STATUS_TONES, type StatusTone } from '@/constants/shell'
import {
  REPOSITORY_TAB_KIND,
  TAB_MOVE_LEFT_DELTA,
  TAB_MOVE_RIGHT_DELTA,
  UNAVAILABLE_TAB_DIM_CLASS,
  WORKSPACE_TAB_CLOSE_HIDDEN_CLASS,
  WORKSPACE_TAB_CLOSE_VISIBLE_CLASSES,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_DRAGGING_CLASSES,
  WORKSPACE_TAB_DRAG_TRANSITION_CLASS,
  WORKSPACE_TAB_ICONS,
  WORKSPACE_TAB_MAX_WIDTH_CLASS,
  WORKSPACE_TAB_MIN_WIDTH_CLASS,
  WORKSPACE_TAB_REMOTE_STATUS_LAYOUT_CLASSES,
  WORKSPACE_TAB_REMOTE_WIDTH_CLASS,
  WORKSPACE_TAB_STATUS_LAYOUT_CLASSES,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import { PRIMARY_POINTER_BUTTON } from '@/constants/windowChrome'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { WorkspaceTab } from '@/stores/workspace'

const CLOSE_BUTTON_SELECTOR = '[data-ui="workspace-tab-close"]'

const props = withDefaults(
  defineProps<{ tab: WorkspaceTab; current: boolean; dragging?: boolean; reordering?: boolean; dragOffsetX?: number }>(),
  { dragging: false, reordering: false, dragOffsetX: 0 },
)
const emit = defineEmits<{ select: []; close: []; move: [delta: number]; dragstart: [event: PointerEvent] }>()

const memberRef = ref<InstanceType<typeof GcButton> | null>(null)
const connections = useRemoteConnectionsStore()

const showStatus = computed(() => props.tab.kind === REPOSITORY_TAB_KIND)
const repositoryPath = computed<string | null>(() => props.tab.kind === REPOSITORY_TAB_KIND ? props.tab.repoPath : null)
const remote = computed(() => isRemoteRepository(repositoryPath.value))
const record = computed(() => connections.recordFor(repositoryPath.value))
const displayLabel = computed(() => workspaceTabDisplayLabel(props.tab, record.value))
const hostLabel = computed(() => record.value?.host ?? WORKSPACE_TAB_REMOTE_FALLBACK_HOST)
const healthLabel = computed(() => record.value === null ? REMOTE_CONNECTION_PRESENTATION_COPY.disconnected : remoteConnectionLabel(record.value.health))
const healthTone = computed<StatusTone>(() => record.value === null ? 'failed' : remoteConnectionTone(record.value.health))
// see NGG-244: no per-tab agent-count IPC yet - crates/agents is a placeholder.
const agentCount = 0

function focus(): void {
  memberRef.value?.focus()
  memberRef.value?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' })
}

function onPointerdown(event: PointerEvent): void {
  if (event.button !== PRIMARY_POINTER_BUTTON) return
  const target = event.target
  if (target instanceof Element && target.closest(CLOSE_BUTTON_SELECTOR) !== null) return
  emit('dragstart', event)
}

function onMemberKeydown(event: KeyboardEvent): void {
  if (matchesKeyboardShortcut(event, MOVE_TAB_LEFT_SHORTCUT)) {
    event.preventDefault()
    emit('move', TAB_MOVE_LEFT_DELTA)
  } else if (matchesKeyboardShortcut(event, MOVE_TAB_RIGHT_SHORTCUT)) {
    event.preventDefault()
    emit('move', TAB_MOVE_RIGHT_DELTA)
  }
}

defineExpose({ focus })
</script>

<template>
  <div
    data-ui="workspace-tab"
    :data-tab-id="props.tab.id"
    :data-dragging="props.dragging ? 'true' : undefined"
    :class="[
      props.current ? WORKSPACE_TAB_SURFACE_CLASSES.current : WORKSPACE_TAB_SURFACE_CLASSES.inactive,
      remote ? WORKSPACE_TAB_REMOTE_WIDTH_CLASS : [WORKSPACE_TAB_MIN_WIDTH_CLASS, WORKSPACE_TAB_MAX_WIDTH_CLASS],
      props.reordering && !props.dragging ? WORKSPACE_TAB_DRAG_TRANSITION_CLASS : '',
      props.dragging ? WORKSPACE_TAB_DRAGGING_CLASSES : '',
    ]"
    :style="props.reordering ? { transform: `translateX(${props.dragOffsetX}px)` } : undefined"
    :draggable="false"
    class="group flex h-full flex-1 touch-none select-none items-stretch border pr-[var(--gc-shell-tab-close-inset)]"
    @pointerdown="onPointerdown"
    @dragstart.prevent
  >
    <GcButton unstyled
      ref="memberRef"
      type="button"
      data-ui="workspace-tab-member"
      :data-member-id="props.tab.id"
      :aria-current="props.current ? 'true' : undefined"
      :title="props.reordering ? undefined : displayLabel"
      :class="{ [UNAVAILABLE_TAB_DIM_CLASS]: !props.tab.available }"
      class="flex h-full min-w-0 flex-1 items-center gap-[var(--gc-shell-tab-gap)] bg-transparent pl-[var(--gc-shell-tab-padding-x)] pr-[var(--gc-shell-tab-member-padding-x)] text-gc-12 focus-visible:outline focus-visible:outline-ac"
      @click="emit('select')"
      @keydown="onMemberKeydown"
    >
      <GcIcon :name="WORKSPACE_TAB_ICONS[props.tab.kind]" size="branch" />
      <span class="min-w-0 truncate">{{ displayLabel }}</span>
    </GcButton>
    <div v-if="showStatus" data-ui="workspace-tab-status" :class="[WORKSPACE_TAB_STATUS_LAYOUT_CLASSES, remote ? WORKSPACE_TAB_REMOTE_STATUS_LAYOUT_CLASSES : '']">
      <GcRemoteHostChip v-if="remote" :host="hostLabel" />
      <span v-if="remote" data-ui="workspace-tab-health" role="status" :aria-label="healthLabel" :title="healthLabel" :class="STATUS_TONES[healthTone]" class="h-gc-8 w-gc-8 shrink-0 rounded-full" />
      <GcStatusPill v-else data-ui="workspace-tab-local" tone="neutral" :label="REPOSITORY_COPY.local" />
      <GcAgentCountBadge :count="agentCount" />
    </div>
    <GcButton unstyled
      type="button"
      data-ui="workspace-tab-close"
      :aria-label="WORKSPACE_TAB_COPY.closeTabLabel(displayLabel)"
      :class="[props.current ? '' : WORKSPACE_TAB_CLOSE_HIDDEN_CLASS, WORKSPACE_TAB_CLOSE_VISIBLE_CLASSES]"
      class="flex h-gc-24 w-gc-24 shrink-0 items-center justify-center self-center rounded-gc-4 bg-transparent text-tx2 hover:bg-elev focus-visible:outline focus-visible:outline-ac"
      @click="emit('close')"
    >
      <GcIcon name="close" size="tiny" />
    </GcButton>
  </div>
</template>
