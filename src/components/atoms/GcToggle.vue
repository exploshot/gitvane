<script setup lang="ts">
import { inject } from 'vue'
import type { Ref } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
defineOptions({ inheritAttrs: false })

defineProps<{ id: string; checked: boolean; disabled?: boolean }>()
const emit = defineEmits<{ change: [checked: boolean] }>()

function change(event: Event): void {
  if (event.target instanceof HTMLInputElement) emit('change', event.target.checked)
}
</script>

<template>
  <span class="gc-settings-toggle">
    <input v-bind="$attrs" :id="id" type="checkbox" role="switch" :checked="checked" :aria-describedby="hintId" :disabled="disabled" @change="change">
    <span aria-hidden="true" />
  </span>
</template>
