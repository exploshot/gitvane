<script setup lang="ts">
import { ref } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import {
  UNAVAILABLE_TAB_DIM_CLASS,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_ICONS,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import type { WorkspaceTab } from '@/stores/workspace'

const props = defineProps<{ tab: WorkspaceTab; current: boolean }>()
const emit = defineEmits<{ select: []; close: [] }>()

const memberRef = ref<HTMLButtonElement | null>(null)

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
      :disabled="!props.tab.available"
      :class="{ [UNAVAILABLE_TAB_DIM_CLASS]: !props.tab.available }"
      class="flex h-full min-w-0 items-center gap-[var(--gc-shell-tab-gap)] bg-transparent pl-[var(--gc-shell-tab-padding-x)] pr-[var(--gc-shell-tab-member-padding-x)] text-gc-12 focus-visible:outline focus-visible:outline-ac"
      @click="emit('select')"
    >
      <GcIcon :name="WORKSPACE_TAB_ICONS[props.tab.kind]" size="branch" />
      <span class="min-w-0 truncate">{{ props.tab.label }}</span>
    </button>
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
