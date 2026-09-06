<script setup lang="ts">
import { ref } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { WORKSPACE_TAB_COPY } from '@/constants/workspace'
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
  <div data-ui="workspace-tab" :data-tab-id="props.tab.id" class="flex h-full shrink-0 items-stretch">
    <button
      ref="memberRef"
      type="button"
      data-ui="workspace-tab-member"
      :data-member-id="props.tab.id"
      :aria-current="props.current ? 'true' : undefined"
      :disabled="!props.tab.available"
      :class="[
        props.current ? 'border-ac bg-elev text-tx' : 'border-transparent text-tx3',
        { 'opacity-dimmed': !props.tab.available },
      ]"
      class="flex h-full min-w-0 items-center gap-gc-7 border-b-2 px-gc-16 text-gc-12 focus-visible:outline focus-visible:outline-ac"
      @click="emit('select')"
    >
      <span class="min-w-0 truncate">{{ props.tab.label }}</span>
    </button>
    <button
      type="button"
      data-ui="workspace-tab-close"
      :aria-label="WORKSPACE_TAB_COPY.closeTabLabel(props.tab.label)"
      class="flex shrink-0 items-center px-gc-6 text-tx3 focus-visible:outline focus-visible:outline-ac"
      @click="emit('close')"
    >
      <GcIcon name="close" size="tiny" />
    </button>
  </div>
</template>
