<script setup lang="ts">
import { inject } from 'vue'
import type { Ref } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
defineProps<{ name?: string; value: string | number | boolean; checked: boolean; label?: string; disabled?: boolean }>()
const emit = defineEmits<{ change: [] }>()
</script>

<template>
  <input type="radio" :name="name" :value="String(value)" :checked="checked" :aria-label="label" :aria-describedby="hintId" :disabled="disabled" @change="emit('change')">
</template>
