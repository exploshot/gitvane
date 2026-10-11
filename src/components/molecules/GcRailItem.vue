<script setup lang="ts">
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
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
    <GcListRow
      :disabled="dimmed"
      :selected="active"
      :aria-label="label"
      :aria-describedby="describedBy"
      :aria-current="active ? 'page' : undefined"
      :class="{ 'opacity-dimmed': dimmed }"
      class="rail-item rounded-gc-11"
      @click="$emit('select')"
    >
      <template #leading><span v-if="active" class="absolute bottom-gc-10 left-0 top-gc-10 w-gc-2_5 rounded-gc-3 bg-ac" /><GcIcon :name="icon" size="rail" /></template>
      <template #title><span class="sr-only">{{ label }}</span></template>
    </GcListRow>
  </GcTooltip>
</template>

<style scoped>
.rail-item { position: relative; width: var(--gc-size-60); flex-direction: column; gap: var(--gc-size-4); border: 0; padding: var(--gc-shell-rail-item-padding-y) 0; }
</style>
