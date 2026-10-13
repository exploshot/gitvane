<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'

defineProps<{
  title: string
  body: string
  busy: boolean
  cancelLabel: string
  confirmLabel: string
  ui: string
}>()
const emit = defineEmits<{ cancel: [], confirm: [] }>()
</script>

<template>
  <GcModal open role="alertdialog" :title="title" @close="busy ? undefined : emit('cancel')">
    <p :data-ui="`${ui}.body`" class="text-gc-13 text-tx">{{ body }}</p>
    <template #actions>
      <GcButton :data-ui="`${ui}.cancel`" variant="secondary" autofocus :disabled="busy" @click="busy ? undefined : emit('cancel')">{{ cancelLabel }}</GcButton>
      <GcButton :data-ui="`${ui}.confirm`" variant="primary" :disabled="busy" @click="busy ? undefined : emit('confirm')">{{ confirmLabel }}</GcButton>
    </template>
  </GcModal>
</template>
