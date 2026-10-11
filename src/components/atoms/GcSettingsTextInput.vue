<script setup lang="ts">
import GcTextInput from '@/components/atoms/GcTextInput.vue'
withDefaults(defineProps<{ label: string; type?: 'text' | 'search' | 'email' | 'password' | 'number' | 'url'; placeholder?: string; mono?: boolean; disabled?: boolean; invalid?: boolean }>(), { type: 'text' })
const model = defineModel<string>({ required: true })
</script>

<template>
  <GcTextInput v-model="model" class="gc-settings-input" :class="{ 'gc-settings-input-mono': mono }" :type="type" :placeholder="placeholder" :aria-label="label" :disabled="disabled" :aria-invalid="invalid || undefined" />
</template>

<style scoped>
.gc-settings-input { min-width: 0; height: var(--gc-size-30); padding: 0 var(--gc-size-11); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.gc-settings-input:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-settings-input:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
.gc-settings-input-mono { font-family: var(--gc-font-mono); }
</style>
