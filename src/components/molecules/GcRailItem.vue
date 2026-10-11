<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{
  icon: IconName
  label: string
  active?: boolean
  dimmed?: boolean
}>(), { active: false, dimmed: false })

defineEmits<{ select: [] }>()
</script>

<template>
  <GcTooltip :text="label" v-slot="{ describedBy }">
    <GcButton unstyled
      type="button"
      :disabled="dimmed"
      :aria-label="label"
      :aria-describedby="describedBy"
      :aria-current="active ? 'page' : undefined"
      :class="[active ? 'bg-acbg text-ac2' : 'text-tx3', { 'opacity-dimmed': dimmed }]"
      class="relative flex w-gc-60 flex-col items-center gap-gc-4 rounded-gc-11 py-[var(--gc-shell-rail-item-padding-y)] focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed"
      @click="$emit('select')"
    >
      <span v-if="active" class="absolute bottom-gc-10 left-0 top-gc-10 w-gc-2_5 rounded-gc-3 bg-ac" />
      <GcIcon :name="icon" size="rail" />
    </GcButton>
  </GcTooltip>
</template>
