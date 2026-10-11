<script setup lang="ts">
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { savedPrViewDraftToQuery, savedPrViewQueryToDraft, savedPrViewRejectedToDraft } from '@/composables/savedPrViewFilter'
import { useDebouncedFn } from '@/composables/useDebouncedFn'
import type { SavedPrViewDraftClause } from '@/composables/savedPrViewFilter'
import type { SavedPrViewEntry } from '@/composables/savedPrViewOrder'
import {
  SAVED_PR_VIEW_CLAUSE_FIELDS,
  SAVED_PR_VIEW_BOOLEAN_OPTIONS,
  SAVED_PR_VIEW_COPY,
  SAVED_PR_VIEW_DEFAULT_CLAUSE_FIELD,
  SAVED_PR_VIEW_DEFAULT_BOOLEAN,
  SAVED_PR_VIEW_DEFAULT_STATE,
  SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS,
  SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS,
  SAVED_PR_VIEW_STATE_OPTIONS,
} from '@/constants/savedPrViews'
import type { SavedPrViewClauseField } from '@/constants/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { savedPrViewErrorMessage } from '@/utils/savedPrViewError'
import type { PrQuery, SavedPrViewInput, SavedPrViewMatchPreview } from '@/types/generated/bindings'

const props = defineProps<{
  open: boolean
  entry: SavedPrViewEntry | null
  savedId: string | null
  namespace: string
  nextSortOrder: number
  pending: boolean
}>()

const emit = defineEmits<{
  close: []
  submit: [input: SavedPrViewInput]
}>()

const store = useSavedPrViewsStore()
const name = ref('')
const clauses = ref<SavedPrViewDraftClause[]>([])
const operator = ref<'and' | 'or'>('and')
const rawMode = ref(false)
const rawQuery = ref('')
const rejectedClauses = ref<string[]>([])
const preview = ref<SavedPrViewMatchPreview | null>(null)
const previewing = ref(false)
const previewError = ref<string | null>(null)
useBackgroundStatusTask({ kind: 'component-progress', active: () => previewing.value,
  subject: () => SAVED_PR_VIEW_COPY.previewPending, identityKey: () => props.savedId ?? props.namespace,
  failure: () => previewError.value })
let previewGeneration = 0

function defaultClause(): SavedPrViewDraftClause {
  return { field: SAVED_PR_VIEW_DEFAULT_CLAUSE_FIELD, value: SAVED_PR_VIEW_DEFAULT_STATE }
}

const title = computed(() => (props.entry === null ? SAVED_PR_VIEW_COPY.createTitle : SAVED_PR_VIEW_COPY.editTitle))
const query = computed<PrQuery | null>(() => {
  if (!rawMode.value) return savedPrViewDraftToQuery(clauses.value, operator.value)
  if (rawQuery.value.length > SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS) return null
  try {
    const parsed: unknown = JSON.parse(rawQuery.value)
    return typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed)
      ? parsed as PrQuery : null
  } catch {
    return null
  }
})
const submittable = computed(() => name.value.trim().length > 0 && query.value !== null
  && rejectedClauses.value.length === 0
  && (!(rawMode.value || props.entry?.kind === 'rejected')
    || preview.value !== null && previewError.value === null && !previewing.value)
  && !props.pending)

const previewLabel = computed<string>(() => {
  if (query.value === null) return SAVED_PR_VIEW_COPY.previewEmpty
  if (previewing.value) return SAVED_PR_VIEW_COPY.previewPending
  if (previewError.value !== null) return SAVED_PR_VIEW_COPY.previewEmpty
  const matched = preview.value
  if (matched === null) return SAVED_PR_VIEW_COPY.previewEmpty
  return matched.truncated
    ? SAVED_PR_VIEW_COPY.matchesTruncated(matched.limit)
    : SAVED_PR_VIEW_COPY.matches(matched.matched)
})

const debouncedPreview = useDebouncedFn((next: PrQuery, generation: number) => {
  void store.previewMatches(next).then((matched) => {
    if (generation !== previewGeneration) return
    preview.value = matched
    previewing.value = false
  }).catch((reason: unknown) => {
    if (generation !== previewGeneration) return
    preview.value = null
    const message = savedPrViewErrorMessage(reason, SAVED_PR_VIEW_COPY.previewFailed)
    previewError.value = message
    previewing.value = false
  })
}, SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)

function reset(): void {
  debouncedPreview.cancel()
  previewGeneration++
  preview.value = null
  previewing.value = false
  previewError.value = null
  rejectedClauses.value = []
  const entry = props.entry
  if (entry === null) {
    name.value = ''
    clauses.value = [defaultClause()]
    operator.value = 'and'
    rawMode.value = false
    rawQuery.value = ''
    return
  }
  name.value = entry.name
  if (entry.kind === 'rejected') {
    const repair = savedPrViewRejectedToDraft(entry.rejection)
    rawMode.value = repair.rawMode
    rawQuery.value = repair.rawQuery
    operator.value = repair.operator
    clauses.value = repair.clauses
    rejectedClauses.value = repair.rejectedClauses
    return
  }
  const draft = savedPrViewQueryToDraft(entry.view.filter)
  rawMode.value = draft === null
  rawQuery.value = JSON.stringify(entry.view.filter, null, 2)
  operator.value = draft?.operator ?? 'and'
  clauses.value = draft?.clauses ?? []
}

watch(() => [props.open, props.entry] as const, ([open]) => { if (open) reset() }, { immediate: true })

watch([() => props.open, query, () => store.providerAccountId], ([open, next, accountId]) => {
  debouncedPreview.cancel()
  previewGeneration++
  previewError.value = null
  if (!open || next === null || accountId === null) {
    preview.value = null
    previewing.value = false
    return
  }
  const generation = previewGeneration
  previewing.value = true
  debouncedPreview.run(next, generation)
}, { immediate: true })

function addClause(): void {
  clauses.value = [...clauses.value, defaultClause()]
}

function removeClause(index: number): void {
  clauses.value = clauses.value.filter((_, position) => position !== index)
}

function removeRejectedClause(index: number): void {
  rejectedClauses.value = rejectedClauses.value.filter((_, position) => position !== index)
  if (clauses.value.length === 0 && !rawMode.value) clauses.value = [defaultClause()]
}

function setField(index: number, field: SavedPrViewClauseField): void {
  clauses.value = clauses.value.map((clause, position) => (
    position === index
      ? { field, negated: clause.negated, value: field === 'state' ? SAVED_PR_VIEW_DEFAULT_STATE
        : field === 'hasConflict' || field === 'isStacked' ? SAVED_PR_VIEW_DEFAULT_BOOLEAN : '' }
      : clause
  ))
}

function setValue(index: number, value: string): void {
  clauses.value = clauses.value.map((clause, position) => (
    position === index ? { ...clause, value } : clause
  ))
}

function setNegated(index: number, negated: boolean): void {
  clauses.value = clauses.value.map((clause, position) => (
    position === index ? { ...clause, negated } : clause
  ))
}

function onOperatorChange(event: Event): void {
  const target = event.target
  if (target instanceof HTMLSelectElement && (target.value === 'and' || target.value === 'or')) operator.value = target.value
}

function onNegatedChange(index: number, event: Event): void {
  const target = event.target
  if (target instanceof HTMLInputElement) setNegated(index, target.checked)
}

function onRawQueryInput(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLTextAreaElement)) return
  target.value = target.value.slice(0, SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS)
  rawQuery.value = target.value
}

function onFieldChange(index: number, event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLSelectElement)) return
  const option = SAVED_PR_VIEW_CLAUSE_FIELDS.find(candidate => candidate.id === target.value)
  if (option !== undefined) setField(index, option.id)
}

function onValueChange(index: number, event: Event): void {
  const target = event.target
  if (target instanceof HTMLInputElement || target instanceof HTMLSelectElement) setValue(index, target.value)
}

function submit(): void {
  const filter = query.value
  if (!submittable.value || filter === null) return
  emit('submit', {
    id: props.savedId ?? props.entry?.id ?? null,
    name: name.value.trim(),
    filter,
    sortOrder: props.entry?.sortOrder ?? props.nextSortOrder,
  })
}
</script>

<template>
  <GcModal :open="open" :title="title" @close="emit('close')">
    <form :data-ui="namespace" class="saved-view-editor" @submit.prevent="submit">
      <label class="saved-view-field">
        <span>{{ SAVED_PR_VIEW_COPY.nameLabel }}</span>
        <GcTextInput
          v-model="name"
          type="text"
          :data-ui="`${namespace}.name`"
          :placeholder="SAVED_PR_VIEW_COPY.namePlaceholder"
        />
      </label>

      <label v-if="rawMode" class="saved-view-field">
        <span>{{ SAVED_PR_VIEW_COPY.rawQueryLabel }}</span>
        <GcTextarea
          :value="rawQuery"
          :maxlength="SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS"
          :data-ui="`${namespace}.raw-query`"
          rows="8"
          @input="onRawQueryInput"
       />
        <span>{{ SAVED_PR_VIEW_COPY.rawQueryHelp }}</span>
      </label>

      <div v-for="(clause, index) in rejectedClauses" :key="index" :data-ui="`${namespace}.invalid-clause`" class="saved-view-invalid-clause">
        <span>{{ clause }}</span>
        <GcButton unstyled type="button" :data-ui="`${namespace}.invalid-clause.remove`" @click="removeRejectedClause(index)">{{ SAVED_PR_VIEW_COPY.removeCondition }}</GcButton>
      </div>

      <fieldset v-if="!rawMode" class="saved-view-conditions">
        <legend>{{ SAVED_PR_VIEW_COPY.conditionsLabel }}</legend>
        <GcSelect :data-ui="`${namespace}.operator`" :value="operator" @change="onOperatorChange">
          <option value="and">{{ SAVED_PR_VIEW_COPY.allConditions }}</option>
          <option value="or">{{ SAVED_PR_VIEW_COPY.anyCondition }}</option>
        </GcSelect>
        <div v-for="(clause, index) in clauses" :key="index" :data-ui="`${namespace}.clause`" class="saved-view-clause">
          <label class="saved-view-clause-control">
            <span class="sr-only">{{ SAVED_PR_VIEW_COPY.conditionFieldLabel }}</span>
            <GcSelect :data-ui="`${namespace}.clause.field`" :value="clause.field" @change="onFieldChange(index, $event)">
              <option v-for="field in SAVED_PR_VIEW_CLAUSE_FIELDS" :key="field.id" :value="field.id">{{ field.label }}</option>
            </GcSelect>
          </label>
          <label class="saved-view-clause-control">
            <span class="sr-only">{{ clause.field === 'state' ? SAVED_PR_VIEW_COPY.conditionStateLabel : SAVED_PR_VIEW_COPY.conditionValueLabel }}</span>
            <GcSelect v-if="clause.field === 'state'" :data-ui="`${namespace}.clause.state`" :value="clause.value" @change="onValueChange(index, $event)">
              <option v-for="option in SAVED_PR_VIEW_STATE_OPTIONS" :key="option.id" :value="option.id">{{ option.label }}</option>
            </GcSelect>
            <GcSelect v-else-if="clause.field === 'hasConflict' || clause.field === 'isStacked'" :data-ui="`${namespace}.clause.boolean`" :value="clause.value" @change="onValueChange(index, $event)">
              <option v-for="option in SAVED_PR_VIEW_BOOLEAN_OPTIONS" :key="option.id" :value="option.id">{{ option.label }}</option>
            </GcSelect>
            <GcTextInput
              v-else
              type="text"
              :data-ui="`${namespace}.clause.value`"
              :value="clause.value"
              :placeholder="SAVED_PR_VIEW_COPY.conditionValuePlaceholder"
              @input="onValueChange(index, $event)"
            />
          </label>
          <label class="saved-view-clause-negated">
            <input type="checkbox" :data-ui="`${namespace}.clause.negated`" :checked="clause.negated === true" @change="onNegatedChange(index, $event)">
            <span>{{ SAVED_PR_VIEW_COPY.negateCondition }}</span>
          </label>
          <GcButton unstyled
            type="button"
            :data-ui="`${namespace}.clause.remove`"
            :aria-label="SAVED_PR_VIEW_COPY.removeCondition"
            class="saved-view-clause-remove"
            @click="removeClause(index)"
          >{{ SAVED_PR_VIEW_COPY.removeCondition }}</GcButton>
        </div>
        <GcButton :data-ui="`${namespace}.add-clause`" @click="addClause">{{ SAVED_PR_VIEW_COPY.addCondition }}</GcButton>
      </fieldset>

      <p role="status" :data-ui="`${namespace}.preview`" class="saved-view-editor-preview">{{ previewLabel }}</p>

      <div class="saved-view-editor-actions">
        <GcButton :data-ui="`${namespace}.cancel`" @click="emit('close')">{{ SAVED_PR_VIEW_COPY.cancel }}</GcButton>
        <GcButton variant="primary" :data-ui="`${namespace}.submit`" :disabled="!submittable" @click="submit">{{ SAVED_PR_VIEW_COPY.save }}</GcButton>
      </div>
    </form>
  </GcModal>
</template>

<style scoped>
.saved-view-editor { display: flex; flex-direction: column; gap: var(--gc-size-12); min-width: 320px; }
.saved-view-field { display: flex; flex-direction: column; gap: var(--gc-size-4); font-size: var(--gc-size-11); }
.saved-view-field input { border: 1px solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); padding: var(--gc-size-4) var(--gc-size-6); }
.saved-view-field textarea { border: 1px solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); padding: var(--gc-size-4) var(--gc-size-6); font-family: monospace; }
.saved-view-conditions { display: flex; flex-direction: column; gap: var(--gc-size-6); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-8); }
.saved-view-conditions legend { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-clause { display: flex; align-items: center; gap: var(--gc-size-6); }
.saved-view-clause-control { flex: 1; min-width: 0; }
.saved-view-clause-negated { display: flex; align-items: center; gap: var(--gc-size-4); font-size: var(--gc-size-10); }
.saved-view-clause-control select, .saved-view-clause-control input { width: 100%; border: 1px solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); padding: var(--gc-size-4) var(--gc-size-6); font-size: var(--gc-size-11); }
.saved-view-clause-remove { flex: none; font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-clause-remove:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
.saved-view-editor-preview { font-size: var(--gc-size-11); color: var(--gc-tx2); }
.saved-view-editor-note { font-size: var(--gc-size-11); color: var(--gc-tx2); }
.saved-view-invalid-clause { display: flex; justify-content: space-between; gap: var(--gc-size-6); color: var(--gc-tx2); font-size: var(--gc-size-11); }
.saved-view-editor-actions { display: flex; justify-content: flex-end; gap: var(--gc-size-6); }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
</style>
