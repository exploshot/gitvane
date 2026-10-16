<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcFileInput from '@/components/atoms/GcFileInput.vue'
import GcFeedbackAttachmentPreview from '@/components/molecules/GcFeedbackAttachmentPreview.vue'
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  FEEDBACK_ANONYMOUS_DEFAULT,
  FEEDBACK_DEFAULT_KIND,
  FEEDBACK_COPY as copy,
  FEEDBACK_EMAIL_PATTERN,
  FEEDBACK_LIMITS as limits,
  FEEDBACK_IMAGE_ACCEPT,
  FEEDBACK_IMAGE_EXTENSIONS,
  FEEDBACK_PASTED_IMAGE_NAME,
  FEEDBACK_CAPTURE_PAINT_FRAMES,
} from '@/constants/feedback'
import { commands } from '@/api/ipcCommands'
import type { FeedbackAttachment, FeedbackKind, FeedbackReporter } from '@/types/generated/bindings'
import { feedbackFailureKey, useFeedbackStore } from '@/stores/feedback'
import { useMessagesStore } from '@/stores/messages'
import { trackFeedbackTask, useBackgroundTasksStore } from '@/stores/backgroundTasks'

const FEEDBACK_TASK_KIND = 'component-progress'
const FEEDBACK_LOAD_TASK_IDENTITY = 'feedback-kind-loader'
const FEEDBACK_SUBMIT_TASK_IDENTITY = 'feedback-submitter'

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
const feedback = useFeedbackStore()
const tasks = useBackgroundTasksStore()
const attachments = ref<FeedbackAttachment[]>([])
const logText = ref<string | null>(null)
const capturePending = ref(false)
const logsPending = ref(false)
const addingImages = ref(false)
const attachmentBusy = computed(() => capturePending.value || logsPending.value || addingImages.value)
const hasScreenshot = computed(() => attachments.value.some(attachment => attachment.kind === 'viewScreenshot'))
const hasLogs = computed(() => attachments.value.some(attachment => attachment.kind === 'logs'))
let loadSequence = 0
let submitSequence = 0
const emailValid = computed(() => anonymous.value || FEEDBACK_EMAIL_PATTERN.test(email.value))
watch([email, anonymous], () => {
  if (!emailValid.value && email.value) feedback.reportInvalidEmail()
  else useMessagesStore().dismissKey('feedback:invalid-email')
})

watch(anonymous, value => { if (value) email.value = '' })

async function load(): Promise<void> {
  if (loading.value) return
  loading.value = true
  error.value = ''
  const sequence = ++loadSequence
  const tracked = await trackFeedbackTask(tasks, { kind: FEEDBACK_TASK_KIND, subject: copy.loadTask,
    identityKey: FEEDBACK_LOAD_TASK_IDENTITY, phase: 'running' }, commands.getFeedbackKinds,
  { isCurrent: () => sequence === loadSequence,
    caught: () => copy.failed,
    onFailure: message => { error.value = message; feedback.reportFailure(message, 'load') } })
  if (tracked.kind === 'completed') {
    useMessagesStore().dismissKey(feedbackFailureKey('load'))
    kinds.value = tracked.value
    if (!tracked.value.some(kind => kind.id === kindId.value)) kindId.value = defaultKindId()
  }
  if (sequence === loadSequence) loading.value = false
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
  attachments.value = []
  logText.value = null
}

function close(): void {
  if (sending.value || attachmentBusy.value) return
  open.value = false
  loadSequence += 1
  loading.value = false
  tasks.abandonOwner(FEEDBACK_LOAD_TASK_IDENTITY, [FEEDBACK_TASK_KIND])
}

function reportAttachmentError(message: string, operation: 'screenshot' | 'logs' | 'images'): void {
  feedback.reportAttachmentFailure(message, operation)
}

function attachmentBytes(attachment: FeedbackAttachment): number {
  const encoded = attachment.dataBase64
  const padding = encoded.endsWith('==') ? 2 : encoded.endsWith('=') ? 1 : 0
  return encoded.length * 3 / 4 - padding
}

function addAttachment(attachment: FeedbackAttachment, operation: 'screenshot' | 'logs' | 'images'): string | null {
  if (attachments.value.length >= limits.attachments) {
    reportAttachmentError(copy.imageLimit, operation)
    return copy.imageLimit
  }
  const bytes = attachmentBytes(attachment)
  if (bytes > (attachment.kind === 'logs' ? limits.logBytes : limits.fileBytes)) {
    reportAttachmentError(attachment.kind === 'logs' ? copy.logLimit : copy.fileLimit, operation)
    return attachment.kind === 'logs' ? copy.logLimit : copy.fileLimit
  }
  if (attachments.value.reduce((total, item) => total + attachmentBytes(item), bytes) > limits.totalBytes) {
    reportAttachmentError(copy.totalLimit, operation)
    return copy.totalLimit
  }
  attachments.value = [...attachments.value, attachment]
  return null
}

function removeAttachment(attachment: FeedbackAttachment): void {
  if (sending.value || attachmentBusy.value) return
  attachments.value = attachments.value.filter(item => item !== attachment)
  if (attachment.kind === 'logs') logText.value = null
}

async function toggleScreenshot(checked: boolean): Promise<void> {
  if (!checked) {
    attachments.value = attachments.value.filter(attachment => attachment.kind !== 'viewScreenshot')
    return
  }
  if (sending.value || attachmentBusy.value || hasScreenshot.value) return
  if (attachments.value.length >= limits.attachments) { reportAttachmentError(copy.imageLimit, 'screenshot'); return }
  capturePending.value = true
  const task = tasks.begin({ kind: 'component-progress', subject: copy.screenshotProgress, phase: 'running' })
  let failure: string | null = null
  try {
    open.value = false
    await nextTick()
    for (let frame = 0; frame < FEEDBACK_CAPTURE_PAINT_FRAMES; frame += 1) {
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()))
    }
    const result = await commands.captureFeedbackView()
    if (result.status === 'error') {
      failure = result.error.message
      reportAttachmentError(failure, 'screenshot')
      return
    }
    failure = addAttachment(result.data, 'screenshot')
  } catch {
    failure = copy.screenshotFailed
    reportAttachmentError(failure, 'screenshot')
  } finally {
    if (failure === null) {
      tasks.settle(task)
      useMessagesStore().dismissKey(feedbackFailureKey('screenshot'))
    }
    else tasks.fail(task, failure, null, false)
    open.value = true
    capturePending.value = false
  }
}

function matchesLogPreview(attachment: FeedbackAttachment, text: string): boolean {
  if (attachment.kind !== 'logs' || attachment.contentType !== 'text/plain') return false
  try {
    const binary = atob(attachment.dataBase64)
    const bytes = Uint8Array.from(binary, character => character.charCodeAt(0))
    return new TextDecoder().decode(bytes) === text
  } catch { return false }
}

async function toggleLogs(checked: boolean): Promise<void> {
  if (!checked) {
    attachments.value = attachments.value.filter(attachment => attachment.kind !== 'logs')
    logText.value = null
    return
  }
  if (sending.value || attachmentBusy.value || hasLogs.value) return
  if (attachments.value.length >= limits.attachments) { reportAttachmentError(copy.imageLimit, 'logs'); return }
  logsPending.value = true
  const task = tasks.begin({ kind: 'component-progress', subject: copy.logsProgress, phase: 'running' })
  let failure: string | null = null
  try {
    const result = await commands.getFeedbackLogPreview()
    if (result.status === 'error') { failure = result.error.message; reportAttachmentError(failure, 'logs'); return }
    if (!matchesLogPreview(result.data.attachment, result.data.text)) {
      failure = copy.logsFailed
      reportAttachmentError(failure, 'logs')
      return
    }
    failure = addAttachment(result.data.attachment, 'logs')
    if (failure === null) logText.value = result.data.text
  } catch { failure = copy.logsFailed; reportAttachmentError(failure, 'logs') }
  finally {
    if (failure === null) {
      tasks.settle(task)
      useMessagesStore().dismissKey(feedbackFailureKey('logs'))
    }
    else tasks.fail(task, failure, null, false)
    logsPending.value = false
  }
}

function readImage(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onerror = () => reject(new Error(copy.imageReadFailed))
    reader.onload = () => {
      if (typeof reader.result !== 'string') { reject(new Error(copy.imageReadFailed)); return }
      const separator = reader.result.indexOf(',')
      if (separator < 0) { reject(new Error(copy.imageReadFailed)); return }
      resolve(reader.result.slice(separator + 1))
    }
    reader.readAsDataURL(file)
  })
}

async function addImages(files: readonly File[]): Promise<void> {
  if (sending.value || attachmentBusy.value) return
  addingImages.value = true
  const task = tasks.begin({ kind: 'component-progress', subject: copy.imagesProgress, phase: 'running' })
  let failure: string | null = null
  try {
    for (const file of files) {
      if (attachments.value.length >= limits.attachments) { failure = copy.imageLimit; reportAttachmentError(failure, 'images'); break }
      if (file.size > limits.fileBytes) { failure = copy.fileLimit; reportAttachmentError(failure, 'images'); continue }
      if (attachments.value.reduce((total, item) => total + attachmentBytes(item), file.size) > limits.totalBytes) {
        failure = copy.totalLimit
        reportAttachmentError(failure, 'images')
        continue
      }
      try {
        const result = await commands.validateFeedbackImage(file.name, await readImage(file))
        if (result.status === 'error') { failure = result.error.message; reportAttachmentError(failure, 'images'); continue }
        const attachmentFailure = addAttachment(result.data, 'images')
        if (attachmentFailure !== null) failure = attachmentFailure
      } catch { failure = copy.imageReadFailed; reportAttachmentError(failure, 'images') }
    }
  } catch { failure = copy.imageReadFailed; reportAttachmentError(failure, 'images') }
  finally {
    if (failure === null) {
      tasks.settle(task)
      useMessagesStore().dismissKey(feedbackFailureKey('images'))
    }
    else tasks.fail(task, failure, null, false)
    addingImages.value = false
  }
}

function onPaste(event: ClipboardEvent): void {
  const files = Array.from(event.clipboardData?.files ?? [])
  if (files.length === 0) return
  event.preventDefault()
  void addImages(files.map(file => {
    if (file.name) return file
    const extension = FEEDBACK_IMAGE_EXTENSIONS[file.type as keyof typeof FEEDBACK_IMAGE_EXTENSIONS]
    return extension ? new File([file], `${FEEDBACK_PASTED_IMAGE_NAME}${extension}`, { type: file.type }) : file
  }))
}

function onDrop(event: DragEvent): void {
  const files = Array.from(event.dataTransfer?.files ?? [])
  if (files.length === 0) return
  event.preventDefault()
  void addImages(files)
}

async function submit(): Promise<void> {
  if (sending.value || loading.value || attachmentBusy.value || !kindId.value || !emailValid.value) return
  sending.value = true
  error.value = ''
  const sequence = ++submitSequence
  const reporter: FeedbackReporter = anonymous.value
    ? { kind: 'anonymous' }
    : { kind: 'named', email: email.value }
  const tracked = await trackFeedbackTask(tasks, { kind: FEEDBACK_TASK_KIND, subject: copy.send,
    identityKey: FEEDBACK_SUBMIT_TASK_IDENTITY, phase: 'running' },
  () => commands.submitFeedback({ reporter, summary: summary.value, description: description.value,
    kindId: kindId.value, attachments: [...attachments.value] }),
  { isCurrent: () => sequence === submitSequence,
    caught: () => copy.uncertain,
    onFailure: message => { error.value = message; feedback.reportFailure(message, 'submit') } })
  if (tracked.kind === 'completed') {
    feedback.reportSuccess(reporter.kind === 'anonymous' ? null : tracked.value.issueId)
    reset()
    open.value = false
  }
  if (sequence === submitSequence) sending.value = false
}

onBeforeUnmount(() => {
  loadSequence += 1
  submitSequence += 1
  tasks.abandonOwner(FEEDBACK_LOAD_TASK_IDENTITY, [FEEDBACK_TASK_KIND])
  tasks.abandonOwner(FEEDBACK_SUBMIT_TASK_IDENTITY, [FEEDBACK_TASK_KIND])
})
</script>

<template>
  <GcButton size="iconSmall" variant="icon" type="button" :title="copy.title" :aria-label="copy.title" data-ui="feedback.open" @click="show">
    <GcIcon name="file" size="utility" />
  </GcButton>
  <GcModal :open="open" :title="copy.title" @close="close" @paste="onPaste" @drop="onDrop" @dragover.prevent>
    <form :id="formId" class="flex min-w-0 flex-col gap-gc-12" @submit.prevent="submit">
      <p class="text-gc-12 text-tx2">{{ copy.privacy }}</p>
      <GcFormField class="flex items-center gap-gc-6" :label="copy.anonymous" inline><GcCheckbox v-model="anonymous" :label="copy.anonymous" :disabled="sending" data-ui="feedback.anonymous" /></GcFormField>
      <p v-if="anonymous" class="text-gc-12 text-tx2">{{ copy.anonymousHint }}</p>
      <GcFormField required v-else class="flex flex-col gap-gc-4" :label="copy.email"><GcTextInput v-model="email" type="email" required :maxlength="limits.email" :disabled="sending" autocomplete="email" data-ui="feedback.email" surface="raised" class="p-gc-6 text-tx" /></GcFormField>

      <GcFormField required class="flex flex-col gap-gc-4" :label="copy.summary"><GcTextInput v-model="summary" required :maxlength="limits.summary" :disabled="sending" data-ui="feedback.summary" surface="raised" class="p-gc-6 text-tx" /></GcFormField>
      <GcFormField class="flex flex-col gap-gc-4" :label="copy.description"><GcTextarea v-model="description" :maxlength="limits.description" :disabled="sending" rows="6" surface="raised" class="p-gc-6 text-tx" /></GcFormField>
      <GcFormField required class="flex flex-col gap-gc-4" :label="copy.type"><GcSelect v-model="kindId" required :disabled="sending || loading" surface="raised" class="p-gc-6 text-tx"><option v-for="kind in kinds" :key="kind.id" :value="kind.id">{{ kind.name }}</option></GcSelect></GcFormField>
      <section class="flex min-w-0 flex-col gap-gc-6" :aria-label="copy.attachments">
        <h3 class="text-gc-12 font-semibold">{{ copy.attachments }}</h3>
        <GcFormField class="flex items-center gap-gc-6" :label="copy.screenshot" inline><GcCheckbox :model-value="hasScreenshot" :label="copy.screenshot" :disabled="sending || attachmentBusy" data-ui="feedback.screenshot" @update:model-value="toggleScreenshot" /></GcFormField>
        <label class="text-gc-12">{{ copy.images }}
          <GcFileInput :label="copy.images" :accept="FEEDBACK_IMAGE_ACCEPT" multiple :disabled="sending || attachmentBusy" class="block max-w-full text-gc-12" data-ui="feedback.images" @change="addImages" />
        </label>
        <p class="text-gc-12 text-tx2">{{ copy.imageHint }}</p>
        <GcFormField class="flex items-center gap-gc-6" :label="copy.logs" inline><GcCheckbox :model-value="hasLogs" :label="copy.logs" :disabled="sending || attachmentBusy" data-ui="feedback.logs" @update:model-value="toggleLogs" /></GcFormField>
        <GcFeedbackAttachmentPreview v-for="(attachment, index) in attachments" :key="`${attachment.kind}:${index}`" :attachment="attachment" :log-text="attachment.kind === 'logs' ? logText ?? undefined : undefined" :disabled="sending || attachmentBusy" @remove="removeAttachment(attachment)" />
      </section>
      <GcButton size="text" variant="accent" v-if="kinds.length === 0 && !loading" type="button"  @click="load">{{ copy.retry }}</GcButton>
    </form>
    <template #actions>
      <GcButton size="sm" type="button" :disabled="sending" @click="close">{{ copy.close }}</GcButton>
      <GcButton size="sm" variant="primary" type="submit" :form="formId" :disabled="sending || loading || attachmentBusy || kinds.length === 0 || !emailValid">{{ copy.send }}</GcButton>
    </template>
  </GcModal>
</template>
