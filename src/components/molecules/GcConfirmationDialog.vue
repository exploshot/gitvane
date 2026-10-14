<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { BUTTON_SIZES } from '@/constants/shell'

withDefaults(defineProps<{
  body?: string
  busy: boolean
  cancelLabel: string
  confirmLabel: string
  ui: string
  buttonSize?: keyof typeof BUTTON_SIZES
  confirmDisabled?: boolean
  cancelDisabled?: boolean
  hooks?: {
    wrapper?: Readonly<Record<string, string>>
    confirm?: Readonly<Record<string, string>>
    cancel?: Readonly<Record<string, string>>
  }
}>(), { buttonSize: 'default' })
const emit = defineEmits<{ cancel: [], confirm: [] }>()
</script>

<template>
  <div v-if="body" v-bind="hooks?.wrapper" class="flex flex-col gap-gc-6">
    <p :data-ui="`${ui}.body`" class="text-gc-12 text-tx2">{{ body }}</p>
    <div class="flex gap-gc-8">
      <GcButton :size="buttonSize" :data-ui="`${ui}.confirm`" v-bind="hooks?.confirm" variant="primary" :disabled="busy || confirmDisabled" @click="busy || confirmDisabled ? undefined : emit('confirm')">{{ confirmLabel }}</GcButton>
      <GcButton :size="buttonSize" :data-ui="`${ui}.cancel`" v-bind="hooks?.cancel" variant="secondary" :disabled="cancelDisabled" @click="cancelDisabled ? undefined : emit('cancel')">{{ cancelLabel }}</GcButton>
    </div>
  </div>
  <div v-else v-bind="hooks?.wrapper" class="flex gap-gc-8">
    <GcButton :size="buttonSize" :data-ui="`${ui}.confirm`" v-bind="hooks?.confirm" variant="primary" :disabled="busy || confirmDisabled" @click="busy || confirmDisabled ? undefined : emit('confirm')">{{ confirmLabel }}</GcButton>
    <GcButton :size="buttonSize" :data-ui="`${ui}.cancel`" v-bind="hooks?.cancel" variant="secondary" :disabled="cancelDisabled" @click="cancelDisabled ? undefined : emit('cancel')">{{ cancelLabel }}</GcButton>
  </div>
</template>
