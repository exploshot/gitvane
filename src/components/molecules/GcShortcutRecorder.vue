<script setup lang="ts">
import { ref } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcKeyCap from '@/components/atoms/GcKeyCap.vue'
import { chordFromKeyboardEvent, KEYBOARD_BINDING_COPY } from '@/constants/keyboardShortcuts'

defineProps<{ tokens: readonly string[]; disabled?: boolean; changed?: boolean }>()
const emit = defineEmits<{ record: [chord: string]; reset: [] }>()
const recording = ref(false)

function onKeydown(event: KeyboardEvent): void {
  if (!recording.value) return
  event.preventDefault()
  event.stopPropagation()
  if (event.key === 'Escape') { recording.value = false; return }
  const chord = chordFromKeyboardEvent(event)
  if (chord === null) return
  recording.value = false
  emit('record', chord)
}
</script>

<template>
  <div class="flex items-center gap-gc-4">
    <span v-if="!recording" class="flex items-center gap-gc-4"><GcKeyCap v-for="(token, index) in tokens" :key="index" :token="token" /></span>
    <GcButton :disabled="disabled" @click="recording = true" @keydown="onKeydown">{{ recording ? KEYBOARD_BINDING_COPY.recording : KEYBOARD_BINDING_COPY.record }}</GcButton>
    <GcButton v-if="changed" :disabled="disabled" @click="emit('reset')">{{ KEYBOARD_BINDING_COPY.reset }}</GcButton>
  </div>
</template>
