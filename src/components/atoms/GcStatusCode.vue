<script setup lang="ts">
import { REPOSITORY_STATUS_COPY, STATUS_CODE_LETTERS, STATUS_CODE_TONES } from '@/constants/repositoryStatus'
import type { WorkingTreeStatus } from '@/types/generated/bindings'

defineProps<{ status: WorkingTreeStatus }>()
</script>

<template>
  <span
    data-status-code
    :data-status="status"
    :title="REPOSITORY_STATUS_COPY.statuses[status]"
    :aria-label="REPOSITORY_STATUS_COPY.statuses[status]"
    :class="STATUS_CODE_TONES[status]"
    class="w-gc-15 shrink-0 font-mono text-gc-11 font-bold"
  >{{ STATUS_CODE_LETTERS[status] }}</span>
</template>
