<script setup lang="ts">
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { computed, ref, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  FEEDBACK_ANONYMOUS_DEFAULT,
  FEEDBACK_COPY as copy,
  FEEDBACK_EMAIL_PATTERN,
  FEEDBACK_LIMITS as limits,
} from '@/constants/feedback'
import { MIN_HIT_TARGET_CLASSES } from '@/constants/shell'
import { commands } from '@/api/ipcCommands'
import type { FeedbackKind, FeedbackReporter } from '@/types/generated/bindings'
import { useMessagesStore } from '@/stores/messages'

const open = ref(false)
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
watch(error, failure => {
  if (failure) messages.add({ key: `feedback:${failure}`, severity: 'error', source: copy.title, text: failure })
})
const receipt = ref('')
watch(receipt, value => {
  if (value) messages.add({ key: `feedback-receipt:${value}`, severity: 'info', source: copy.title, text: copy.received(value) })
})

const emailValid = computed(() => anonymous.value || FEEDBACK_EMAIL_PATTERN.test(email.value))

watch(anonymous, value => { if (value) email.value = '' })

async function load(): Promise<void> {
  if (loading.value) return
  loading.value = true
  error.value = ''
  try {
    const result = await commands.getFeedbackKinds()
    if (result.status === 'error') { error.value = result.error.message; return }
    kinds.value = result.data
    if (!result.data.some(kind => kind.id === kindId.value)) kindId.value = result.data.find(kind => kind.name === 'Question')?.id ?? result.data[0]?.id ?? ''
  } catch { error.value = copy.failed }
  finally { loading.value = false }
}

function show(): void {
  receipt.value = ''
  open.value = true
  if (kinds.value.length === 0) void load()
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
    receipt.value = result.data.issueId
    email.value = ''; summary.value = ''; description.value = ''
  } catch { error.value = copy.uncertain }
  finally { sending.value = false }
}
</script>

<template>
  <GcButton unstyled type="button" :title="copy.title" :aria-label="copy.title" :class="[MIN_HIT_TARGET_CLASSES, 'text-tx2 hover:text-tx focus-visible:outline focus-visible:outline-ac']" data-ui="feedback.open" @click="show">
    <GcIcon name="file" size="utility" />
  </GcButton>
  <GcModal :open="open" :title="copy.title" @close="close">
    <form v-if="!receipt" class="flex min-w-0 flex-col gap-gc-12" @submit.prevent="submit">
      <p class="text-gc-12 text-tx2">{{ copy.privacy }}</p>
      <label class="flex items-center gap-gc-6"><GcCheckbox v-model="anonymous" :label="copy.anonymous" :disabled="sending" data-ui="feedback.anonymous" />{{ copy.anonymous }}</label>
      <p v-if="anonymous" class="text-gc-12 text-tx2">{{ copy.anonymousHint }}</p>
      <label v-else class="flex flex-col gap-gc-4">{{ copy.email }}<GcTextInput v-model="email" type="email" required :maxlength="limits.email" :disabled="sending" autocomplete="email" data-ui="feedback.email" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" /></label>

      <label class="flex flex-col gap-gc-4">{{ copy.summary }}<GcTextInput v-model="summary" required :maxlength="limits.summary" :disabled="sending" data-ui="feedback.summary" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" /></label>
      <label class="flex flex-col gap-gc-4">{{ copy.description }}<GcTextarea v-model="description" :maxlength="limits.description" :disabled="sending" rows="6" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" /></label>
      <label class="flex flex-col gap-gc-4">{{ copy.type }}<GcSelect v-model="kindId" required :disabled="sending || loading" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"><option v-for="kind in kinds" :key="kind.id" :value="kind.id">{{ kind.name }}</option></GcSelect></label>
      <p v-if="loading" role="status">{{ copy.loading }}</p>

      <GcButton unstyled v-if="kinds.length === 0 && !loading" type="button" class="text-ac" @click="load">{{ copy.retry }}</GcButton>
      <GcButton unstyled type="submit" :disabled="sending || loading || kinds.length === 0 || !emailValid" class="rounded-gc-6 bg-ac p-gc-8 text-on-accent disabled:opacity-50">{{ sending ? copy.sending : copy.send }}</GcButton>
    </form>
    <GcButton unstyled type="button" :disabled="sending" class="mt-gc-12 rounded-gc-6 border border-bd p-gc-6 text-tx2" @click="close">{{ copy.close }}</GcButton>
  </GcModal>
</template>
