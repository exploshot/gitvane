<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { EXPLORER_COPY } from '@/constants/explorer'

const props = defineProps<{ path: string; dirtyCount: number | null }>()
const emit = defineEmits<{ inspect: [path: string] }>()
</script>

<template>
  <button
    type="button"
    data-ui="explorer-worktree-badge"
    :data-worktree-path="path"
    :aria-label="`${EXPLORER_COPY.inspect(path)} · ${dirtyCount === null ? EXPLORER_COPY.statusUnknown : dirtyCount === 0 ? EXPLORER_COPY.clean : EXPLORER_COPY.changed(dirtyCount)}`"
    :title="path"
    :class="dirtyCount !== null && dirtyCount > 0 ? 'text-amber' : 'text-tx3'"
    class="inline-flex h-gc-24 shrink-0 items-center gap-gc-3 rounded-gc-3 px-gc-4 text-gc-10 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac"
    @click="emit('inspect', props.path)"
  >
    <GcIcon name="worktree" size="branch" />
    <span>{{ dirtyCount === null ? EXPLORER_COPY.statusUnknown : dirtyCount === 0 ? EXPLORER_COPY.clean : EXPLORER_COPY.changed(dirtyCount) }}</span>
  </button>
</template>
