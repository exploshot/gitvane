<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { WORKSPACE_TAB_AGENT_BADGE_COPY } from '@/constants/workspace'

const props = defineProps<{ count: number }>()
</script>

<template>
  <span
    v-if="props.count > 0"
    data-ui="agent-count-badge"
    :aria-label="WORKSPACE_TAB_AGENT_BADGE_COPY.label(props.count)"
    class="inline-flex h-gc-19 shrink-0 items-center gap-gc-4 rounded-gc-20 bg-elev2 px-gc-7 text-gc-10_5 font-semibold leading-none text-tx2"
  >
    <GcIcon name="agents" size="chip" />
    {{ props.count }}
  </span>
</template>
