<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcRadio from '@/components/atoms/GcRadio.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { PROGRAMME_PRESENTATION_COPY as copy, PROGRAMME_QUESTION_STATE_LABELS } from '@/constants/programmePresentation'
import type { ProgrammeDecision, ProgrammeQuestion, ProgrammeSuggestionResolution } from '@/types/generated/bindings'

const props = defineProps<{ question: ProgrammeQuestion; decision: ProgrammeDecision | null; disabled: boolean }>()
const emit = defineEmits<{
  answer: [questionId: string, optionId: string, note: string | null];
  'resolve-suggestion': [questionId: string, resolution: ProgrammeSuggestionResolution];
}>()
const optionId = ref<string | null>(null)
const note = ref('')
const editable = computed(() => !props.disabled && props.question.state === 'open')
const suggested = computed(() => props.question.source === 'agent' && props.question.state === 'suggested')
watch([
  () => props.question.id,
  () => props.question.contentHash,
  () => props.question.state,
  () => props.decision?.optionId,
  () => props.decision?.note,
], () => {
  optionId.value = props.decision?.optionId ?? null
  note.value = props.decision?.note ?? ''
}, { immediate: true })

function answer(): void {
  if (!editable.value || optionId.value === null) return
  if (!props.question.options.some(option => option.id === optionId.value)) return
  emit('answer', props.question.id, optionId.value, note.value.trim() === '' ? null : note.value)
}

function resolveSuggestion(resolution: ProgrammeSuggestionResolution): void {
  if (props.disabled || !suggested.value) return
  emit('resolve-suggestion', props.question.id, resolution)
}
</script>

<template>
  <fieldset class="programme-question" :disabled="disabled" :data-question-id="question.id" data-ui="programme.question">
    <legend class="text-gc-12 font-semibold text-tx">{{ question.prompt }}</legend>
    <div class="flex flex-wrap gap-gc-6">
      <GcStatusPill tone="neutral" :label="PROGRAMME_QUESTION_STATE_LABELS[question.state]" />
      <GcStatusPill v-if="question.required" tone="warning" :label="copy.required" />
    </div>
    <label v-for="option in question.options" :key="option.id" class="flex items-center gap-gc-8 text-gc-12 text-tx2">
      <GcRadio :name="question.id" :value="option.id" :checked="optionId === option.id" :disabled="!editable" @change="optionId = option.id" />
      <span>{{ option.label }}</span>
      <GcStatusPill v-if="question.recommendedOptionId === option.id" tone="accent" :label="copy.recommended" />
    </label>
    <GcTextarea v-model="note" :aria-label="copy.note" :placeholder="copy.note" :disabled="!editable" surface="sunken" class="programme-question-note" />
    <GcButton v-if="question.state === 'open'" size="sm" variant="primary" :disabled="!editable || optionId === null" data-ui="programme.question-answer" @click="answer">{{ copy.answer }}</GcButton>
    <div v-if="suggested" class="flex flex-wrap gap-gc-8">
      <GcButton size="sm" variant="primary" :disabled="disabled" data-ui="programme.suggestion-accept" @click="resolveSuggestion('accept')">{{ copy.acceptSuggestion }}</GcButton>
      <GcButton size="sm" :disabled="disabled" data-ui="programme.suggestion-dismiss" @click="resolveSuggestion('dismiss')">{{ copy.dismissSuggestion }}</GcButton>
    </div>
  </fieldset>
</template>

<style scoped>
.programme-question { display: flex; min-width: 0; flex-direction: column; align-items: flex-start; gap: var(--gc-size-10); padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); }
.programme-question-note { align-self: stretch; min-height: var(--gc-size-64); padding: var(--gc-size-8); font-size: var(--gc-size-12); color: var(--gc-tx); }
</style>
