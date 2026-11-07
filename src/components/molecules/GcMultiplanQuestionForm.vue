<script setup lang="ts">
import { computed, ref } from 'vue'
import type { MultiplanQuestionDraft } from '@/api/multiplan'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { MULTIPLAN_PRESENTATION_COPY as copy } from '@/constants/multiplanPresentation'
import {
  MULTIPLAN_QUESTION_MIN_OPTIONS, MULTIPLAN_QUESTION_MAX_OPTIONS, MULTIPLAN_QUESTION_MAX_PROMPT_BYTES,
  MULTIPLAN_QUESTION_MAX_OPTION_BYTES, MULTIPLAN_QUESTION_MAX_NOTE_BYTES,
} from '@/constants/multiplanQuestions'

const props = defineProps<{ disabled: boolean }>()
const emit = defineEmits<{ ask: [draft: MultiplanQuestionDraft, complete: (saved: boolean) => void] }>()
const expanded = ref(false)
const prompt = ref('')
const options = ref<string[]>([])
const recommendation = ref('')
const recommendationNote = ref('')
const required = ref(true)
const encoder = new TextEncoder()
const choices = computed(() => options.value.map(option => option.trim()))
const recommendations = computed(() => [{ value: '', label: copy.noRecommendation },
  ...options.value.map((option, index) => ({ value: String(index), label: option.trim() || copy.questionOption(index + 1) }))])
const valid = computed(() => validText(prompt.value.trim(), MULTIPLAN_QUESTION_MAX_PROMPT_BYTES)
  && choices.value.length >= MULTIPLAN_QUESTION_MIN_OPTIONS && choices.value.length <= MULTIPLAN_QUESTION_MAX_OPTIONS
  && choices.value.every(option => validText(option, MULTIPLAN_QUESTION_MAX_OPTION_BYTES))
  && new Set(choices.value).size === choices.value.length
  && (recommendation.value === '' || options.value.some((_, index) => String(index) === recommendation.value))
  && (recommendation.value === '' || encoder.encode(recommendationNote.value).length <= MULTIPLAN_QUESTION_MAX_NOTE_BYTES))

function validText(value: string, limit: number): boolean {
  return value.length > 0 && encoder.encode(value).length <= limit && !/\p{Cc}/u.test(value)
}

function open(): void {
  if (props.disabled) return
  prompt.value = ''
  options.value = Array.from({ length: MULTIPLAN_QUESTION_MIN_OPTIONS }, () => '')
  recommendation.value = ''
  recommendationNote.value = ''
  required.value = true
  expanded.value = true
}

function addOption(): void {
  if (!props.disabled && options.value.length < MULTIPLAN_QUESTION_MAX_OPTIONS) options.value.push('')
}

function removeOption(index: number): void {
  if (props.disabled || options.value.length <= MULTIPLAN_QUESTION_MIN_OPTIONS) return
  options.value.splice(index, 1)
  recommendation.value = ''
  recommendationNote.value = ''
}

function submit(): void {
  if (props.disabled || !valid.value) return
  emit('ask', { prompt: prompt.value.trim(), options: [...choices.value], required: required.value,
    recommendedOptionIndex: recommendation.value === '' ? null : Number(recommendation.value),
    recommendationNote: recommendation.value === '' || recommendationNote.value.trim() === '' ? null : recommendationNote.value,
  }, saved => { if (saved) expanded.value = false })
}
</script>

<template>
  <GcButton v-if="!expanded" size="sm" :disabled="disabled" data-ui="multiplan.ask-question" @click="open">{{ copy.askQuestion }}</GcButton>
  <form v-else class="multiplan-question-form" data-ui="multiplan.question-form" @submit.prevent="submit">
    <GcFormField :label="copy.questionPrompt" required>
      <GcTextInput v-model="prompt" required :maxlength="MULTIPLAN_QUESTION_MAX_PROMPT_BYTES" :disabled="disabled" variant="settings" data-ui="multiplan.question-prompt" />
    </GcFormField>
    <div v-for="(_, index) in options" :key="index" class="multiplan-question-option">
      <GcFormField :label="copy.questionOption(index + 1)" required>
        <GcTextInput v-model="options[index]" required :maxlength="MULTIPLAN_QUESTION_MAX_OPTION_BYTES" :disabled="disabled" variant="settings" data-ui="multiplan.question-option" />
      </GcFormField>
      <GcButton type="button" size="sm" :disabled="disabled || options.length <= MULTIPLAN_QUESTION_MIN_OPTIONS" data-ui="multiplan.question-remove-option" @click="removeOption(index)">{{ copy.removeQuestionOption(index + 1) }}</GcButton>
    </div>
    <GcButton type="button" size="sm" :disabled="disabled || options.length >= MULTIPLAN_QUESTION_MAX_OPTIONS" data-ui="multiplan.question-add-option" @click="addOption">{{ copy.addQuestionOption }}</GcButton>
    <GcFormField :label="copy.questionRecommendation">
      <GcSelect v-model="recommendation" :options="recommendations" :disabled="disabled" variant="settings" data-ui="multiplan.question-recommendation" />
    </GcFormField>
    <GcFormField :label="copy.recommendationNote">
      <GcTextarea v-model="recommendationNote" :maxlength="MULTIPLAN_QUESTION_MAX_NOTE_BYTES" :disabled="disabled || recommendation === ''" surface="sunken" class="multiplan-question-note" data-ui="multiplan.question-recommendation-note" />
    </GcFormField>
    <GcFormField :label="copy.required" inline>
      <GcCheckbox v-model="required" :label="copy.required" :disabled="disabled" data-ui="multiplan.question-required" />
    </GcFormField>
    <div class="flex flex-wrap gap-gc-8">
      <GcButton type="submit" size="sm" variant="primary" :disabled="disabled || !valid" data-ui="multiplan.question-submit">{{ copy.askQuestion }}</GcButton>
      <GcButton type="button" size="sm" :disabled="disabled" data-ui="multiplan.question-cancel" @click="expanded = false">{{ copy.cancel }}</GcButton>
    </div>
  </form>
</template>

<style scoped>
.multiplan-question-form { display: flex; min-width: 0; flex-direction: column; align-items: stretch; gap: var(--gc-size-10); padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); }
.multiplan-question-option { display: flex; flex-wrap: wrap; align-items: end; gap: var(--gc-size-8); }
.multiplan-question-option > label { flex: 1; }
.multiplan-question-note { min-height: var(--gc-size-64); padding: var(--gc-size-8); font-size: var(--gc-size-12); color: var(--gc-tx); }
</style>
