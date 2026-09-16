<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { MARKDOWN_TOOLBAR_ACTIONS, REVIEW_DRAFT_COPY as copy } from '@/constants/reviewDrafts'

const props = withDefaults(defineProps<{ initialBody?: string; saving?: boolean; saveLabel?: string; disabled?: boolean; disabledReason?: string | null }>(), {
  initialBody: '',
  saving: false,
  saveLabel: undefined,
  disabled: false,
  disabledReason: null,
})
const emit = defineEmits<{ save: [body: string]; cancel: [] }>()

const body = ref(props.initialBody)
const mode = ref<'write' | 'preview'>('write')
const confirmingDiscard = ref(false)
const textarea = ref<HTMLTextAreaElement | null>(null)

const dirty = computed(() => body.value.trim() !== props.initialBody.trim())
const preview = computed(() => renderSafeMarkdown(body.value))
const resolvedSaveLabel = computed(() => props.saveLabel ?? copy.saveDraft)
const canSubmit = computed(() => !props.saving && !props.disabled && body.value.trim().length > 0)

watch(() => props.initialBody, (value) => { body.value = value })

function applyToolbarAction(action: (typeof MARKDOWN_TOOLBAR_ACTIONS)[number]): void {
  const element = textarea.value
  if (element === null) return
  const start = element.selectionStart
  const end = element.selectionEnd
  const selected = body.value.slice(start, end) || action.placeholder
  body.value = `${body.value.slice(0, start)}${action.prefix}${selected}${action.suffix}${body.value.slice(end)}`
  void nextTick(() => {
    element.focus()
    const cursor = start + action.prefix.length
    element.setSelectionRange(cursor, cursor + selected.length)
  })
}

function requestCancel(): void {
  if (dirty.value) { confirmingDiscard.value = true; return }
  emit('cancel')
}
function confirmDiscard(): void { confirmingDiscard.value = false; emit('cancel') }
function keepEditing(): void { confirmingDiscard.value = false }
function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  event.preventDefault()
  requestCancel()
}
function submit(): void {
  if (!canSubmit.value) return
  emit('save', body.value)
}
defineExpose({ focus: () => textarea.value?.focus() })
</script>

<template>
  <div class="rv-composer" data-ui="pr-comment-composer" @keydown="onKeydown">
    <div v-if="confirmingDiscard" class="rv-composer-confirm" role="alertdialog" :aria-label="copy.discardTitle">
      <p>{{ copy.discardBody }}</p>
      <div class="rv-composer-confirm-actions">
        <GcButton @click="keepEditing">{{ copy.keepEditing }}</GcButton>
        <GcButton variant="primary" @click="confirmDiscard">{{ copy.discardConfirm }}</GcButton>
      </div>
    </div>
    <template v-else>
      <div class="rv-composer-tabs" role="tablist">
        <button type="button" role="tab" :aria-selected="mode === 'write'" :class="{ active: mode === 'write' }" @click="mode = 'write'">{{ copy.write }}</button>
        <button type="button" role="tab" :aria-selected="mode === 'preview'" :class="{ active: mode === 'preview' }" @click="mode = 'preview'">{{ copy.preview }}</button>
      </div>
      <div v-if="mode === 'write'" class="rv-composer-toolbar" role="toolbar">
        <button v-for="action in MARKDOWN_TOOLBAR_ACTIONS" :key="action.id" type="button" :disabled="saving || disabled" :aria-label="action.label" :title="action.label" @click="applyToolbarAction(action)">
          {{ action.label.charAt(0) }}
        </button>
      </div>
      <textarea v-if="mode === 'write'" ref="textarea" v-model="body" class="rv-composer-input" rows="4" :placeholder="copy.placeholder" :disabled="saving || disabled" />
      <div v-else class="rv-composer-preview" v-html="preview.length ? preview : `<p>${copy.emptyPreview}</p>`" />
      <p v-if="disabled && disabledReason" class="rv-composer-error">{{ disabledReason }}</p>
      <div class="rv-composer-actions">
        <GcButton :disabled="saving" @click="requestCancel">{{ copy.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!canSubmit" @click="submit">{{ saving ? copy.saving : resolvedSaveLabel }}</GcButton>
      </div>
    </template>
  </div>
</template>

<style scoped>
.rv-composer { display: grid; gap: var(--gc-size-8); padding: var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); }
.rv-composer-tabs { display: flex; gap: var(--gc-size-8); }
.rv-composer-tabs button { padding: 4px 8px; font-size: var(--gc-size-11); color: var(--gc-tx3); border-bottom: 2px solid transparent; }
.rv-composer-tabs button.active { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.rv-composer-toolbar { display: flex; gap: 4px; }
.rv-composer-toolbar button { width: 22px; height: 22px; border-radius: 4px; font-size: 11px; font-weight: 700; color: var(--gc-tx3); }
.rv-composer-toolbar button:hover, .rv-composer-toolbar button:focus-visible { background: var(--gc-elev2); color: var(--gc-tx); }
.rv-composer-input { min-height: 72px; resize: vertical; background: var(--gc-bg); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); padding: 8px; color: var(--gc-tx); font-size: 13px; font-family: inherit; }
.rv-composer-input:focus { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.rv-composer-preview { min-height: 72px; padding: 8px; font-size: 13px; overflow-wrap: anywhere; color: var(--gc-tx2); }
.rv-composer-preview :deep(p) { white-space: pre-wrap; }
.rv-composer-preview :deep(code) { background: var(--gc-elev2); padding: 0 4px; border-radius: 3px; }
.rv-composer-actions { display: flex; justify-content: flex-end; gap: 8px; }
.rv-composer-confirm { display: grid; gap: 8px; font-size: 12px; }
.rv-composer-confirm-actions { display: flex; justify-content: flex-end; gap: 8px; }
.rv-composer-error { color: var(--gc-red); font-size: 12px; }
</style>
