<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{
  label: string
  icon: IconName
  chevronLabel: string
  primaryUi: string
  chevronUi: string
  disabled?: boolean
  chevronDisabled?: boolean
  primaryExpanded?: boolean
  chevronExpanded?: boolean
  controls?: string
  describedBy?: string
}>(), { disabled: false, chevronDisabled: false, primaryExpanded: undefined, chevronExpanded: undefined, controls: undefined, describedBy: undefined })

const emit = defineEmits<{ primary: [event: MouseEvent]; chevron: [event: MouseEvent] }>()
defineSlots<{ menu?(): unknown }>()
</script>

<template>
  <div class="gc-split-button">
    <GcButton
      size="control" variant="quiet" type="button" :data-ui="primaryUi" :disabled="disabled"
      :aria-describedby="describedBy" :aria-expanded="primaryExpanded" :aria-controls="primaryExpanded ? controls : undefined"
      @click="emit('primary', $event)"
    >
      <GcIcon :name="icon" size="tiny" />{{ label }}
    </GcButton>
    <GcMenuButton v-if="$slots.menu" :label="chevronLabel" :data-ui="chevronUi" :disabled="chevronDisabled" appearance="command">
      <GcIcon name="chevronDown" size="tiny" />
      <template #panel><slot name="menu" /></template>
    </GcMenuButton>
    <GcButton
      v-else size="control" variant="quiet" type="button" :data-ui="chevronUi" :disabled="chevronDisabled"
      :aria-label="chevronLabel" aria-haspopup="dialog" :aria-expanded="chevronExpanded" :aria-controls="chevronExpanded ? controls : undefined"
      @click="emit('chevron', $event)"
    >
      <GcIcon name="chevronDown" size="tiny" />
    </GcButton>
  </div>
</template>

<style scoped>
.gc-split-button { display: inline-flex; align-items: stretch; overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); }
.gc-split-button > * + * { border-left: var(--gc-size-1) solid var(--gc-bd); }
.gc-split-button :deep(button) { border-radius: 0; border-width: 0; }
.gc-split-button :deep(button:focus-visible) { outline-offset: calc(-1 * var(--gc-size-2)); }
</style>
