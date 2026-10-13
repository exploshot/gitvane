<script setup lang="ts">
import { inject } from 'vue'
import type { Ref } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
defineProps<{ label: string; disabled?: boolean }>()
const model = defineModel<boolean>({ required: true })
</script>

<template>
  <input v-model="model" class="gc-checkbox" type="checkbox" :aria-label="label" :aria-describedby="hintId" :disabled="disabled">
</template>

<style scoped>
.gc-checkbox { width: var(--gc-size-15); height: var(--gc-size-15); flex: none; accent-color: var(--gc-ac); border-radius: var(--gc-size-4); }
.gc-checkbox:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-checkbox:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
</style>
