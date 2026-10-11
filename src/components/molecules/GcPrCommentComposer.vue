<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcKeyCap from '@/components/atoms/GcKeyCap.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { MARKDOWN_TOOLBAR_ACTIONS, REVIEW_DRAFT_COPY as copy } from '@/constants/reviewDrafts'

const props = withDefaults(defineProps<{ initialBody?: string; savedBody?: string; saving?: boolean; saveLabel?: string; disabled?: boolean; inline?: boolean; contextLabel?: string | null; contextPath?: string | null; statusLabel?: string | null }>(), {
  initialBody: '',
  savedBody: '',
  saving: false,
  saveLabel: undefined,
  disabled: false,
  inline: false,
  contextLabel: null,
  contextPath: null,
  statusLabel: null,
})
const emit = defineEmits<{ save: [body: string]; cancel: []; 'update:body': [body: string] }>()

const body = ref(props.initialBody)
const mode = ref<'write' | 'preview'>('write')
const tabs = [{ id: 'write', label: copy.write }, { id: 'preview', label: copy.preview }] as const
const confirmingDiscard = ref(false)
const textarea = ref<InstanceType<typeof GcTextarea> | null>(null)

const dirty = computed(() => body.value.trim() !== props.savedBody.trim())
const preview = computed(() => renderSafeMarkdown(body.value))
const resolvedSaveLabel = computed(() => props.saveLabel ?? copy.saveDraft)
const canSubmit = computed(() => !props.saving && !props.disabled && body.value.trim().length > 0)

watch(() => props.initialBody, (value) => { body.value = value })

function setBody(value: string): void {
  body.value = value
  emit('update:body', value)
}

function applyToolbarAction(action: (typeof MARKDOWN_TOOLBAR_ACTIONS)[number]): void {
  const element = textarea.value?.getElement()
  if (element === null || element === undefined) return
  const start = element.selectionStart
  const end = element.selectionEnd
  const selected = body.value.slice(start, end) || action.placeholder
  setBody(`${body.value.slice(0, start)}${action.prefix}${selected}${action.suffix}${body.value.slice(end)}`)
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
  <div class="rv-composer" :class="{ 'rv-composer--inline': inline }" data-ui="pr-comment-composer" @keydown="onKeydown">
    <div v-if="confirmingDiscard" class="rv-composer-confirm" role="alertdialog" :aria-label="copy.discardTitle">
      <p>{{ copy.discardBody }}</p>
      <div class="rv-composer-confirm-actions">
        <GcButton @click="keepEditing">{{ copy.keepEditing }}</GcButton>
        <GcButton variant="primary" @click="confirmDiscard">{{ copy.discardConfirm }}</GcButton>
      </div>
    </div>
    <template v-else>
      <header v-if="inline" class="rv-composer-inline-header">
        <strong>{{ copy.addComment }}</strong>
        <span v-if="contextLabel">{{ contextLabel }}</span>
        <span v-if="contextPath" class="rv-composer-inline-path" :title="contextPath">{{ contextPath }}</span>
        <span class="rv-composer-inline-hint"><GcKeyCap :token="copy.escapeKey" /> {{ copy.escapeHint }}</span>
      </header>
      <GcTabs v-if="!inline" class="rv-composer-tabs" :tabs="tabs" :model-value="mode" size="compact"
        appearance="underline" @update:model-value="mode = $event" />
      <div v-if="!inline && mode === 'write'" class="rv-composer-toolbar" role="toolbar">
        <GcButton size="content" variant="ghost" v-for="action in MARKDOWN_TOOLBAR_ACTIONS" :key="action.id" type="button" :disabled="saving || disabled" :aria-label="action.label" :title="action.label" @click="applyToolbarAction(action)">
          {{ action.label.charAt(0) }}
        </GcButton>
      </div>
      <GcTextarea v-if="inline || mode === 'write'" ref="textarea" :model-value="body" class="rv-composer-input" :class="{ 'rv-composer-input--inline': inline }" rows="4" :placeholder="copy.placeholder" :disabled="saving || disabled" @update:model-value="setBody" />
      <GcEmptyState v-else-if="!inline && !preview.length" class="rv-composer-preview" icon="messageSquare" :line="copy.emptyPreview" />
      <div v-else-if="!inline" class="rv-composer-preview" v-html="preview" />
      <footer class="rv-composer-actions">
        <GcButton :disabled="saving" @click="requestCancel">{{ copy.cancel }}</GcButton>
        <span v-if="inline && statusLabel" class="rv-composer-status">{{ statusLabel }}</span>
        <GcButton variant="primary" :disabled="!canSubmit" @click="submit">{{ saving ? copy.saving : resolvedSaveLabel }}</GcButton>
      </footer>
    </template>
  </div>
</template>

<style scoped>
.rv-composer { display: grid; gap: var(--gc-size-8); padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); }
.rv-composer--inline { max-width: calc(var(--gc-size-392) * 2); margin: var(--gc-size-8) var(--gc-size-18) var(--gc-size-8) var(--gc-review-gutter-width, var(--gc-size-56)); }
.rv-composer-inline-header { display: flex; min-width: 0; align-items: center; gap: var(--gc-size-8); color: var(--gc-tx2); font-size: var(--gc-size-11); }
.rv-composer-inline-header span { color: var(--gc-tx3); }
.rv-composer-inline-path { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--gc-font-mono); }
.rv-composer-inline-hint { display: inline-flex; margin-left: auto; flex: none; align-items: center; gap: var(--gc-size-4); }
.rv-composer-tabs { display: flex; gap: var(--gc-size-8); }
.rv-composer-toolbar { display: flex; gap: var(--gc-size-4); }
.rv-composer-toolbar button { width: var(--gc-size-22); height: var(--gc-size-22); border-radius: var(--gc-size-4); font-size: var(--gc-size-11); font-weight: 700; color: var(--gc-tx3); }
.rv-composer-toolbar button:hover, .rv-composer-toolbar button:focus-visible { background: var(--gc-elev2); color: var(--gc-tx); }
.rv-composer-input { min-height: var(--gc-size-72); resize: vertical; background: var(--gc-bg); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-8); color: var(--gc-tx); font-size: var(--gc-size-13); font-family: inherit; }
.rv-composer-input--inline { min-height: var(--gc-size-72); }
.rv-composer-input:focus { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.rv-composer-preview { min-height: var(--gc-size-72); padding: var(--gc-size-8); font-size: var(--gc-size-13); overflow-wrap: anywhere; color: var(--gc-tx2); }
.rv-composer-preview :deep(p) { white-space: pre-wrap; }
.rv-composer-preview :deep(code) { background: var(--gc-elev2); padding: 0 var(--gc-size-4); border-radius: var(--gc-size-3); }
.rv-composer-actions { display: flex; align-items: center; justify-content: flex-end; gap: var(--gc-size-8); }
.rv-composer-status { margin-left: auto; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.rv-composer-confirm { display: grid; gap: var(--gc-size-8); font-size: var(--gc-size-12); }
.rv-composer-confirm-actions { display: flex; justify-content: flex-end; gap: var(--gc-size-8); }
.rv-composer-error { color: var(--gc-red); font-size: var(--gc-size-12); }
</style>
