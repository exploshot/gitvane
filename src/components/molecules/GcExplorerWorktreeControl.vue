<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { EXPLORER_COPY } from '@/constants/explorer'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'

const props = defineProps<{ path: string; dirtyCount: number | null; unloaded?: boolean; missing?: boolean }>()
const status = computed(() => props.missing ? EXPLORER_COPY.missing : props.dirtyCount === null ? props.unloaded ? EXPLORER_COPY.inspectUnloaded : EXPLORER_COPY.statusUnknown : props.dirtyCount === 0 ? EXPLORER_COPY.clean : EXPLORER_COPY.changed(props.dirtyCount))
const emit = defineEmits<{ inspect: [path: string] }>()
</script>

<template>
  <span class="inline-flex shrink-0">
  <GcTooltip v-slot="{ describedBy }" :text="`${visibleRepositoryText(path)} · ${status}`">
  <GcButton unstyled
    type="button"
    data-ui="explorer-worktree-badge"
    :data-worktree-path="path"
    :aria-label="`${EXPLORER_COPY.inspect(visibleRepositoryText(path))} · ${status}`"
    :aria-describedby="describedBy"
    :title="`${visibleRepositoryText(path)} · ${status}`"
    class="inline-flex shrink-0 rounded-gc-20 focus-visible:outline focus-visible:outline-ac"
    @click="emit('inspect', props.path)"
  >
    <GcStatusPill :tone="missing ? 'danger' : dirtyCount === null ? 'neutral' : dirtyCount === 0 ? 'success' : 'warning'" :label="status" icon="worktree" class="max-w-gc-120" aria-hidden="true" />
  </GcButton>
  </GcTooltip>
  </span>
</template>
