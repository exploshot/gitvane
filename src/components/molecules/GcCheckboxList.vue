<script setup lang="ts">
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'

defineProps<{
  label: string
  options: readonly { id: string; label: string }[]
  emptyLabel: string
  itemDataUi?: string
}>()
const selected = defineModel<string[]>({ required: true })

function toggle(id: string, checked: boolean): void {
  selected.value = checked
    ? [...selected.value.filter(entry => entry !== id), id]
    : selected.value.filter(entry => entry !== id)
}
</script>

<template>
  <div class="gc-checkbox-list" role="group" :aria-label="label">
    <GcFormField v-for="option in options" :key="option.id" inline :label="option.label">
      <GcCheckbox :label="option.label" :data-ui="itemDataUi" :data-value="option.id" :model-value="selected.includes(option.id)" @update:model-value="toggle(option.id, $event)" />
    </GcFormField>
    <p v-if="options.length === 0" class="gc-checkbox-list-empty">{{ emptyLabel }}</p>
  </div>
</template>

<style scoped>
.gc-checkbox-list { display: flex; flex-direction: column; gap: var(--gc-size-4); max-height: var(--gc-size-150); overflow-y: auto; padding: var(--gc-size-4) var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); font-size: var(--gc-size-11); }
.gc-checkbox-list-empty { color: var(--gc-tx2); }
</style>
