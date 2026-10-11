<script setup lang="ts">
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { STASH_COPY } from '@/constants/stash'

const props = defineProps<{ namespace: string, pending: boolean }>()
const emit = defineEmits<{ submit: [message: string, includeUntracked: boolean] }>()

const message = ref('')
const includeUntracked = ref(false)

function reset(): void {
  message.value = ''
  includeUntracked.value = false
}

function submit(): void {
  emit('submit', message.value, includeUntracked.value)
}

defineExpose({ reset })
</script>

<template>
  <form :data-ui="props.namespace" :aria-label="STASH_COPY.stashChanges" class="save-stash-form" @submit.prevent="submit">
    <label>
      {{ STASH_COPY.messageLabel }}
      <GcTextInput v-model="message" type="text" :data-ui="`${props.namespace}.message`" :disabled="pending" />
    </label>
    <label>
      <input v-model="includeUntracked" type="checkbox" :data-ui="`${props.namespace}.include-untracked`" :disabled="pending">
      {{ STASH_COPY.includeUntrackedLabel }}
    </label>
    <GcButton type="submit" :data-ui="`${props.namespace}.submit`" :disabled="pending">{{ STASH_COPY.submit }}</GcButton>
  </form>
</template>

<style scoped>
.save-stash-form { display: flex; flex-direction: column; gap: var(--gc-size-6); }
</style>
