<script setup lang="ts">
import { PROFILE_WRITER_COPY } from '@/constants/profileWriter'
import type { ProfileWriterState } from '@/types/generated/bindings'

defineProps<{ state: ProfileWriterState }>()
</script>

<template>
  <span
    class="shrink-0 font-mono"
    :class="state.kind === 'unknown' ? 'text-amber' : ''"
    data-ui="profile-writer.badge"
    :data-state="state.kind"
    :title="PROFILE_WRITER_COPY.badgeTitle(state)"
  >{{ PROFILE_WRITER_COPY.badgeLabel(state) }}</span>
</template>
