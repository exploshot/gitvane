<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { computed, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  FEEDBACK_ANONYMOUS_DEFAULT,
  FEEDBACK_DEFAULT_KIND,
  FEEDBACK_COPY as copy,
  FEEDBACK_EMAIL_PATTERN,
  FEEDBACK_LIMITS as limits,
} from '@/constants/feedback'
import { commands } from '@/api/ipcCommands'
import type { FeedbackKind, FeedbackReporter } from '@/types/generated/bindings'
import { useMessagesStore } from '@/stores/messages'

const open = ref(false)
const formId = `feedback-form-${useId()}`
const loading = ref(false)
const sending = ref(false)
const anonymous = ref(FEEDBACK_ANONYMOUS_DEFAULT)
const email = ref('')
const summary = ref('')
const description = ref('')
const kindId = ref('')
const kinds = ref<FeedbackKind[]>([])
const error = ref('')
const messages = useMessagesStore()
let successCount = 0
watch(error, failure => {
  if (failure) messages.add({ key: `feedback:${failure}`, severity: 'error', source: copy.title, text: failure })
})

const emailValid = computed(() => anonymous.value || FEEDBACK_EMAIL_PATTERN.test(email.value))
watch([email, anonymous], () => {
  if (!emailValid.value && email.value) messages.add({ key: 'feedback:invalid-email',
    severity: 'error', source: copy.title, text: copy.invalidEmail })
})

watch(anonymous, value => { if (value) email.value = '' })

async function load(): Promise<void> {
  if (loading.value) return
  loading.value = true
  error.value = ''
  try {
    const result = await commands.getFeedbackKinds()
    if (result.status === 'error') { error.value = result.error.message; return }
    kinds.value = result.data
    if (!result.data.some(kind => kind.id === kindId.value)) kindId.value = defaultKindId()
  } catch { error.value = copy.failed }
  finally { loading.value = false }
}

function defaultKindId(): string {
  return (kinds.value.find(kind => kind.name === FEEDBACK_DEFAULT_KIND) ?? kinds.value[0])?.id ?? ''
}

function show(): void {
  open.value = true
  if (kinds.value.length === 0) void load()
}

function reset(): void {
  anonymous.value = FEEDBACK_ANONYMOUS_DEFAULT
  email.value = ''
  summary.value = ''
  description.value = ''
  kindId.value = defaultKindId()
  error.value = ''
}

function close(): void {
  if (!sending.value) open.value = false
}

async function submit(): Promise<void> {
  if (sending.value || loading.value || !kindId.value || !emailValid.value) return
  sending.value = true
  error.value = ''
  try {
    const reporter: FeedbackReporter = anonymous.value
      ? { kind: 'anonymous' }
      : { kind: 'named', email: email.value }
    const result = await commands.submitFeedback({ reporter, summary: summary.value, description: description.value, kindId: kindId.value })
    if (result.status === 'error') { error.value = result.error.message; return }
    successCount += 1
    messages.add({ key: `${copy.successKey}:${successCount}`, severity: 'info', source: copy.title,
      text: anonymous.value ? copy.received : copy.receivedWithId(result.data.issueId) })
    reset()
    open.value = false
  } catch { error.value = copy.uncertain }
  finally { sending.value = false }
}
</script>

<template>
  <GcButton size="iconSmall" variant="icon" type="button" :title="copy.title" :aria-label="copy.title" data-ui="feedback.open" @click="show">
    <GcIcon name="file" size="utility" />
  </GcButton>
  <GcModal :open="open" :title="copy.title" @close="close">
    <form :id="formId" class="flex min-w-0 flex-col gap-gc-12" @submit.prevent="submit">
      <p class="text-gc-12 text-tx2">{{ copy.privacy }}</p>
      <GcFormField class="flex items-center gap-gc-6" :label="copy.anonymous" inline><GcCheckbox v-model="anonymous" :label="copy.anonymous" :disabled="sending" data-ui="feedback.anonymous" /></GcFormField>
      <p v-if="anonymous" class="text-gc-12 text-tx2">{{ copy.anonymousHint }}</p>
      <GcFormField required v-else class="flex flex-col gap-gc-4" :label="copy.email"><GcTextInput v-model="email" type="email" required :maxlength="limits.email" :disabled="sending" autocomplete="email" data-ui="feedback.email" surface="raised" class="p-gc-6 text-tx" /></GcFormField>

      <GcFormField required class="flex flex-col gap-gc-4" :label="copy.summary"><GcTextInput v-model="summary" required :maxlength="limits.summary" :disabled="sending" data-ui="feedback.summary" surface="raised" class="p-gc-6 text-tx" /></GcFormField>
      <GcFormField class="flex flex-col gap-gc-4" :label="copy.description"><GcTextarea v-model="description" :maxlength="limits.description" :disabled="sending" rows="6" surface="raised" class="p-gc-6 text-tx" /></GcFormField>
      <GcFormField required class="flex flex-col gap-gc-4" :label="copy.type"><GcSelect v-model="kindId" required :disabled="sending || loading" surface="raised" class="p-gc-6 text-tx"><option v-for="kind in kinds" :key="kind.id" :value="kind.id">{{ kind.name }}</option></GcSelect></GcFormField>
      <p v-if="loading" role="status">{{ copy.loading }}</p>

      <GcButton size="text" variant="accent" v-if="kinds.length === 0 && !loading" type="button"  @click="load">{{ copy.retry }}</GcButton>
    </form>
    <template #actions>
      <GcButton size="sm" type="button" :disabled="sending" @click="close">{{ copy.close }}</GcButton>
      <GcButton size="sm" variant="primary" type="submit" :form="formId" :disabled="sending || loading || kinds.length === 0 || !emailValid">{{ sending ? copy.sending : copy.send }}</GcButton>
    </template>
  </GcModal>
</template>
