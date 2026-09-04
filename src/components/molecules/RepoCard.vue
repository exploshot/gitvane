<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'

withDefaults(defineProps<{
  path: string
  name: string
  openedAt: string
  openedAtIso: string
  active?: boolean
  disabled?: boolean
}>(), { active: false, disabled: false })

defineEmits<{ open: [] }>()
</script>

<template>
  <GcCard :class="{ '!border-repo-card-border bg-[image:var(--gc-repo-card-active)]': active }">
    <button type="button" :disabled="disabled" class="w-full rounded-gc-13 p-gc-16 text-left focus-visible:outline focus-visible:outline-ac disabled:cursor-wait" @click="$emit('open')">
      <span class="flex items-center gap-gc-10">
        <span :class="active ? 'bg-acbg text-ac2' : 'bg-elev2 text-tx3'" class="flex h-gc-34 w-gc-34 shrink-0 items-center justify-center rounded-gc-9">
          <GcIcon name="folder" size="card" />
        </span>
        <span class="min-w-0 flex-1">
          <span class="block truncate text-gc-14 font-semibold">{{ name }}</span>
          <span :title="path" class="block truncate font-mono text-gc-10_5 text-tx3">{{ path }}</span>
        </span>
      </span>
      <span v-if="$slots.branch" class="mt-gc-14 flex items-center gap-gc-8"><slot name="branch" /></span>
      <span class="mt-gc-11 flex items-center gap-gc-12 text-gc-11 text-tx3">
        <slot name="status" />
        <time :datetime="openedAtIso" class="ml-auto">{{ openedAt }}</time>
      </span>
    </button>
  </GcCard>
</template>
