<script setup lang="ts">
import { computed } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { REF_ICONS, REF_TONES } from '@/constants/repositoryView'
import { GRAPH_REF_ELLIPSIS } from '@/constants/graphWorkspace'
import type { RefTone } from '@/constants/repositoryView'
import type { BranchRef } from '@/types/generated/bindings'

const props = defineProps<{ label: string; tone: RefTone; branch?: BranchRef; worktreeTitle?: string; validDrop?: boolean }>()
const emit = defineEmits<{ dragStart: [event: DragEvent]; dragEnd: []; dragOver: [event: DragEvent]; drop: [event: DragEvent] }>()
const local = () => props.branch?.kind === 'localBranch'
const labelParts = computed(() => {
  const index = props.label.indexOf(GRAPH_REF_ELLIPSIS)
  return index < 0 ? null : { prefix: props.label.slice(0, index), suffix: props.label.slice(index + GRAPH_REF_ELLIPSIS.length) }
})

function start(event: DragEvent): void {
  if (!local()) { event.preventDefault(); return }
  emit('dragStart', event)
}
function over(event: DragEvent): void {
  emit('dragOver', event)
}
function drop(event: DragEvent): void {
  emit('drop', event)
}
</script>

<template>
  <span
    :draggable="local()"
    :data-integration-target="branch?.fullName"
    :data-valid-drop="branch !== undefined && validDrop === true"
    :data-ref-tone="tone"
    :title="branch?.fullName ?? label"
    :class="[REF_TONES[tone], branch !== undefined && validDrop === true ? 'ring-2 ring-teal' : '']"
    class="inline-flex h-gc-19 max-w-full min-w-0 items-center gap-gc-5 rounded-gc-5 border px-gc-7 text-gc-11 font-semibold leading-none"
    @dragstart="start" @dragend="emit('dragEnd')" @dragover="over" @drop="drop"
  >
    <GcIcon class="shrink-0" :name="REF_ICONS[tone]" size="chip" />
    <span v-if="labelParts === null" class="min-w-0 truncate">{{ label }}</span>
    <span v-else class="flex min-w-0 items-center overflow-hidden"><span class="min-w-0 truncate">{{ labelParts.prefix }}</span><span class="shrink-0">{{ GRAPH_REF_ELLIPSIS }}{{ labelParts.suffix }}</span></span>
    <span v-if="worktreeTitle" :title="worktreeTitle" data-worktree-marker class="text-teal"><GcIcon name="worktree" size="tiny" /></span>
  </span>
</template>
