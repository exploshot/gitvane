<script setup lang="ts">
import { ref } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { FEEDBACK_COPY as copy, FEEDBACK_LIMITS as limits } from '@/constants/feedback'
import { commands } from '@/types/generated/bindings'
import type { FeedbackKind } from '@/types/generated/bindings'

const open = ref(false)
const loading = ref(false)
const sending = ref(false)
const email = ref('')
const summary = ref('')
const description = ref('')
const kindId = ref('')
const kinds = ref<FeedbackKind[]>([])
const error = ref('')
const receipt = ref('')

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
  open.value = true
  if (kinds.value.length === 0 && !receipt.value) void load()
}

function close(): void {
  if (!sending.value) open.value = false
}

async function submit(): Promise<void> {
  if (sending.value || loading.value || !kindId.value) return
  sending.value = true
  error.value = ''
  try {
    const result = await commands.submitFeedback({ email: email.value, summary: summary.value, description: description.value, kindId: kindId.value })
    if (result.status === 'error') { error.value = result.error.message; return }
    receipt.value = result.data.issueId
    email.value = ''; summary.value = ''; description.value = ''
  } catch { error.value = copy.uncertain }
  finally { sending.value = false }
}
</script>

<template>
  <button type="button" :title="copy.title" :aria-label="copy.title" class="text-tx2 hover:text-tx focus-visible:outline focus-visible:outline-ac" data-ui="feedback.open" @click="show">
    <GcIcon name="file" size="utility" />
  </button>
  <GcModal :open="open" :title="copy.title" @close="close">
    <p v-if="receipt" role="status" class="text-green">{{ copy.received(receipt) }}</p>
    <form v-else class="flex min-w-0 flex-col gap-gc-12" @submit.prevent="submit">
      <p class="text-gc-12 text-tx2">{{ copy.privacy }}</p>
      <label class="flex flex-col gap-gc-4">{{ copy.email }}<input v-model="email" type="email" required :maxlength="limits.email" :disabled="sending" autocomplete="email" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"></label>
      <label class="flex flex-col gap-gc-4">{{ copy.summary }}<input v-model="summary" required :maxlength="limits.summary" :disabled="sending" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"></label>
      <label class="flex flex-col gap-gc-4">{{ copy.description }}<textarea v-model="description" :maxlength="limits.description" :disabled="sending" rows="6" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" /></label>
      <label class="flex flex-col gap-gc-4">{{ copy.type }}<select v-model="kindId" required :disabled="sending || loading" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"><option v-for="kind in kinds" :key="kind.id" :value="kind.id">{{ kind.name }}</option></select></label>
      <p v-if="loading" role="status">{{ copy.loading }}</p>
      <p v-if="error" role="alert" class="text-red">{{ error }}</p>
      <button v-if="kinds.length === 0 && !loading" type="button" class="text-ac" @click="load">{{ copy.retry }}</button>
      <button type="submit" :disabled="sending || loading || kinds.length === 0" class="rounded-gc-6 bg-ac p-gc-8 text-tx disabled:opacity-50">{{ sending ? copy.sending : copy.send }}</button>
    </form>
    <button type="button" :disabled="sending" class="mt-gc-12 rounded-gc-6 border border-bd p-gc-6 text-tx2" @click="close">{{ copy.close }}</button>
  </GcModal>
</template>
