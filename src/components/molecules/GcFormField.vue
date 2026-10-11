<script setup lang="ts">
import { computed, provide, useId } from 'vue'

import { FORM_FIELD_HINT_ID } from '@/constants/formField'

const props = defineProps<{ label: string; hint?: string; required?: boolean; inline?: boolean; visuallyHidden?: boolean }>()
const hintId = `gc-field-hint-${useId()}`
provide(FORM_FIELD_HINT_ID, computed(() => props.hint ? hintId : undefined))
</script>

<template>
  <label class="form-field" :class="{ 'form-field--inline': inline }"><span class="form-field__label" :class="{ 'sr-only': visuallyHidden }">{{ label }}<span v-if="required" aria-hidden="true"> *</span></span><slot /><small v-if="hint" :id="hintId">{{ hint }}</small></label>
</template>

<style scoped>
.form-field { display: grid; align-content: start; gap: var(--gc-size-4); min-width: 0; }
.form-field--inline { display: inline-flex; align-items: center; }
.form-field--inline :deep(input[type='checkbox']), .form-field--inline :deep(input[type='radio']) { order: -1; }
.form-field__label { color: var(--gc-tx2); font-size: var(--gc-size-12); }
.form-field small { color: var(--gc-tx3); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
</style>
