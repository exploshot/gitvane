<script setup lang="ts" generic="T extends string">
defineProps<{ name: string; label: string; description: string; value: T; disabled?: boolean }>()
const model = defineModel<T>({ required: true })
</script>

<template>
  <label class="gc-settings-radio-card" :class="{ selected: model === value, disabled }">
    <input v-model="model" type="radio" :name="name" :value="value" :disabled="disabled" :aria-label="label" :aria-description="description">
    <span><strong>{{ label }}</strong><span class="description">{{ description }}</span></span>
  </label>
</template>

<style scoped>
.gc-settings-radio-card { display: flex; gap: var(--gc-size-11); padding: var(--gc-size-11) var(--gc-size-13); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-10); margin-bottom: var(--gc-size-9); color: var(--gc-tx2); cursor: pointer; }
.selected { border-color: var(--gc-ac); background: var(--gc-acbg); color: var(--gc-tx); }
.disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
input { width: var(--gc-size-15); height: var(--gc-size-15); flex: none; margin-top: var(--gc-size-1); accent-color: var(--gc-ac); }
input:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
strong { font-size: var(--gc-size-13); font-weight: 600; }
.description { display: block; margin-top: var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-11_5); line-height: var(--gc-line-description); }
</style>
