<script setup lang="ts">
import { computed } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { EXPLORER_COPY } from '@/constants/explorer'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'

const props = defineProps<{ path: string; dirtyCount: number | null; compact?: boolean; unloaded?: boolean; missing?: boolean }>()
const status = computed(() => props.missing ? EXPLORER_COPY.missing : props.dirtyCount === null ? props.unloaded ? EXPLORER_COPY.inspectUnloaded : EXPLORER_COPY.statusUnknown : props.dirtyCount === 0 ? EXPLORER_COPY.clean : EXPLORER_COPY.changed(props.dirtyCount))
const emit = defineEmits<{ inspect: [path: string] }>()
</script>

<template>
  <span class="inline-flex shrink-0">
  <GcTooltip v-slot="{ describedBy }" :text="`${visibleRepositoryText(path)} · ${status}`">
  <button
    type="button"
    data-ui="explorer-worktree-badge"
    :data-worktree-path="path"
    :aria-label="`${EXPLORER_COPY.inspect(visibleRepositoryText(path))} · ${status}`"
    :aria-describedby="describedBy"
    :title="`${visibleRepositoryText(path)} · ${status}`"
    :class="dirtyCount !== null && dirtyCount > 0 ? 'text-amber' : 'text-tx2'"
    class="inline-flex h-gc-24 shrink-0 items-center gap-gc-3 rounded-gc-3 px-gc-4 text-gc-10 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac"
    @click="emit('inspect', props.path)"
  >
    <GcIcon name="worktree" size="branch" />
    <template v-if="compact">
      <GcIcon v-if="missing" name="x" aria-hidden="true" size="branch" />
      <span v-else-if="dirtyCount === null" aria-hidden="true">{{ EXPLORER_COPY.statusUnknownMarker }}</span>
      <GcIcon v-else-if="dirtyCount === 0" name="check" aria-hidden="true" size="branch" />
      <span v-else>{{ dirtyCount }}</span>
    </template>
    <span v-else>{{ status }}</span>
  </button>
  </GcTooltip>
  </span>
</template>
