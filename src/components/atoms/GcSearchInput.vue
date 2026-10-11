<script setup lang="ts">
import { ref } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'

defineOptions({ inheritAttrs: false })
const props = withDefaults(defineProps<{ label: string; placeholder?: string; class?: string; variant?: 'default' | 'switcher' }>(), { variant: 'default' })
const model = defineModel<string>({ required: true })
const input = ref<InstanceType<typeof GcTextInput> | null>(null)
defineExpose({ focus: () => input.value?.focus(), getElement: () => input.value?.getElement() })
</script>

<template>
  <span class="gc-search-input" :class="props.class">
    <GcIcon name="search" size="control" aria-hidden="true" />
    <GcTextInput ref="input" v-model="model" v-bind="$attrs" type="search" class="gc-search-input__control" :class="{ 'gc-search-input__control--switcher': variant === 'switcher' }" :aria-label="props.label" :placeholder="props.placeholder" />
  </span>
</template>

<style scoped>
.gc-search-input { display: inline-flex; align-items: center; min-width: 0; gap: var(--gc-size-6); padding: var(--gc-size-4) var(--gc-size-10); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); color: var(--gc-tx3); }
.gc-search-input:focus-within { border-color: var(--gc-ac); }
.gc-search-input__control { min-width: 0; width: 100%; border: 0; outline: 0; background: transparent; color: var(--gc-tx); font-size: var(--gc-size-12); }
.gc-search-input__control--switcher { padding: var(--gc-size-6) var(--gc-size-8); }
</style>
