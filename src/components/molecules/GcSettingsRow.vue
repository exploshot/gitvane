<script setup lang="ts">
import { computed, provide, useId } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'

const props = defineProps<{ label: string; description?: string; hint?: string; controlId?: string; disabled?: boolean }>()
const rowId = useId()
const descriptionId = `gc-settings-description-${rowId}`
const hintId = `gc-settings-hint-${rowId}`
const describedBy = computed(() => {
  const ids = [props.description ? descriptionId : undefined, props.hint ? hintId : undefined].filter(id => id !== undefined)
  return ids.length ? ids.join(' ') : undefined
})
provide(FORM_FIELD_HINT_ID, describedBy)
</script>

<template>
  <div class="gc-settings-row" :aria-disabled="disabled || undefined">
    <div>
      <label v-if="controlId" :for="controlId" class="gc-settings-label">{{ label }}</label>
      <h4 v-else class="gc-settings-label">{{ label }}</h4>
      <p v-if="description" :id="descriptionId" class="gc-settings-description">{{ description }}</p>
      <p v-if="hint" :id="hintId" class="gc-settings-range-hint">{{ hint }}</p>
    </div>
    <slot :described-by="describedBy" />
  </div>
</template>
