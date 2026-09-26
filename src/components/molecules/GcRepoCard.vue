<script setup lang="ts">
import { computed } from 'vue'

import { WORKSPACE_COPY } from '@/constants/dashboard'
import GcIcon from '@/components/atoms/GcIcon.vue'

const BIDI_CONTROL_PATTERN = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g

function visibleRepositoryText(value: string): string {
  return value.replace(BIDI_CONTROL_PATTERN, character => `\\u${character.charCodeAt(0).toString(16).toUpperCase()}`)
}

const props = withDefaults(defineProps<{
  path: string
  name: string
  openedAt: string
  openedAtIso: string
  active?: boolean
  disabled?: boolean
}>(), { active: false, disabled: false })

const displayName = computed(() => visibleRepositoryText(props.name))
const displayPath = computed(() => visibleRepositoryText(props.path))

defineEmits<{ open: [] }>()
</script>

<template>
  <button type="button" :disabled="disabled" :aria-label="`${active ? WORKSPACE_COPY.resume : WORKSPACE_COPY.open}: ${displayName}`" :title="displayPath" :class="active ? 'bg-acbg' : 'hover:bg-elev'" class="flex w-full items-center gap-gc-12 px-gc-14 py-gc-12 text-left focus-visible:outline focus-visible:outline-ac disabled:cursor-wait" @click="$emit('open')">
    <GcIcon name="folder" size="card" :class="active ? 'text-ac2' : 'text-tx3'" class="shrink-0" />
    <span class="min-w-0 flex-1">
      <span class="flex flex-wrap items-center gap-gc-8"><span class="text-gc-13 font-semibold">{{ displayName }}</span><span v-if="active" class="text-gc-10_5 text-ac2">{{ WORKSPACE_COPY.active }}</span></span>
      <span class="mt-gc-2 block truncate font-mono text-gc-10_5 text-tx3">{{ displayPath }}</span>
      <span v-if="$slots.branch || $slots.status" class="mt-gc-6 flex flex-wrap items-center gap-gc-8 text-gc-11 text-tx2"><slot name="branch" /><slot name="status" /></span>
    </span>
    <span class="flex shrink-0 flex-col items-end gap-gc-4">
      <span class="text-gc-11 text-ac2">{{ active ? WORKSPACE_COPY.resume : WORKSPACE_COPY.open }}</span>
      <time :datetime="openedAtIso" class="text-gc-10_5 text-tx3">{{ openedAt }}</time>
    </span>
  </button>
</template>
