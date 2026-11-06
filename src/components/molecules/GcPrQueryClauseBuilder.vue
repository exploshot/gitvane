<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcCheckboxList from '@/components/molecules/GcCheckboxList.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { savedPrViewClauseForField, savedPrViewDefaultClause } from '@/composables/savedPrViewFilter'
import type { SavedPrViewDraftClause } from '@/composables/savedPrViewFilter'
import {
  SAVED_PR_VIEW_BOOLEAN_OPTIONS,
  SAVED_PR_VIEW_CLAUSE_TEXT_MAX_CHARS,
  SAVED_PR_VIEW_COPY,
  SAVED_PR_VIEW_OPERATOR_OPTIONS,
  SAVED_PR_VIEW_REPOSITORY_FIELD,
  SAVED_PR_VIEW_STATE_OPTIONS,
} from '@/constants/savedPrViews'
import type { SavedPrViewClauseField, SavedPrViewRepositoryOption } from '@/constants/savedPrViews'

const props = defineProps<{
  namespace: string
  fields: readonly { id: SavedPrViewClauseField; label: string }[]
  repositories: readonly SavedPrViewRepositoryOption[]
}>()
const operator = defineModel<'and' | 'or'>('operator', { required: true })
const clauses = defineModel<SavedPrViewDraftClause[]>('clauses', { required: true })

const fieldOptions = computed(() => props.fields.map(field => ({ value: field.id, label: field.label })))
const stateOptions = SAVED_PR_VIEW_STATE_OPTIONS.map(option => ({ value: option.id, label: option.label }))
const booleanOptions = SAVED_PR_VIEW_BOOLEAN_OPTIONS.map(option => ({ value: option.id, label: option.label }))

function repositoryChoices(clause: SavedPrViewDraftClause): SavedPrViewRepositoryOption[] {
  const known = new Set(props.repositories.map(option => option.id))
  const unknownSelected = (clause.values ?? []).filter(id => !known.has(id)).map(id => ({ id, label: id }))
  return [...props.repositories, ...unknownSelected]
}

function replaceClause(index: number, next: SavedPrViewDraftClause): void {
  clauses.value = clauses.value.map((clause, position) => (position === index ? next : clause))
}

function addClause(): void {
  clauses.value = [...clauses.value, savedPrViewDefaultClause()]
}

function removeClause(index: number): void {
  clauses.value = clauses.value.filter((_, position) => position !== index)
}

function setField(index: number, value: string): void {
  const option = props.fields.find(candidate => candidate.id === value)
  const current = clauses.value[index]
  if (option !== undefined && current !== undefined) replaceClause(index, savedPrViewClauseForField(option.id, current.negated))
}

function setValue(index: number, value: string | number): void {
  const current = clauses.value[index]
  if (current !== undefined) replaceClause(index, { ...current, value: String(value) })
}

function setValues(index: number, values: string[]): void {
  const current = clauses.value[index]
  if (current !== undefined) replaceClause(index, { ...current, values })
}

function setNegated(index: number, negated: boolean): void {
  const current = clauses.value[index]
  if (current !== undefined) replaceClause(index, { ...current, negated })
}

function setOperator(value: string): void {
  if (value === 'and' || value === 'or') operator.value = value
}
</script>

<template>
  <fieldset class="clause-builder" :data-ui="`${namespace}.conditions`">
    <legend>{{ SAVED_PR_VIEW_COPY.conditionsLabel }}</legend>
    <GcSelect surface="sunken" :data-ui="`${namespace}.operator`" :label="SAVED_PR_VIEW_COPY.conditionsLabel" :model-value="operator" :options="SAVED_PR_VIEW_OPERATOR_OPTIONS" @update:model-value="setOperator" />
    <div v-for="(clause, index) in clauses" :key="index" :data-ui="`${namespace}.clause`" class="clause-builder-clause">
      <GcFormField visually-hidden class="clause-builder-control" :label="SAVED_PR_VIEW_COPY.conditionFieldLabel">
        <GcSelect surface="sunken" :data-ui="`${namespace}.clause.field`" :model-value="clause.field" :options="fieldOptions" @update:model-value="setField(index, $event)" />
      </GcFormField>
      <GcCheckboxList
        v-if="clause.field === SAVED_PR_VIEW_REPOSITORY_FIELD"
        class="clause-builder-control"
        :data-ui="`${namespace}.clause.repositories`"
        :item-data-ui="`${namespace}.clause.repository`"
        :label="SAVED_PR_VIEW_COPY.conditionRepositoriesLabel"
        :options="repositoryChoices(clause)"
        :empty-label="SAVED_PR_VIEW_COPY.noKnownRepositories"
        :model-value="clause.values ?? []"
        @update:model-value="setValues(index, $event)"
      />
      <GcFormField v-else visually-hidden class="clause-builder-control" :label="clause.field === 'state' ? SAVED_PR_VIEW_COPY.conditionStateLabel : SAVED_PR_VIEW_COPY.conditionValueLabel">
        <GcSelect surface="sunken" v-if="clause.field === 'state'" :data-ui="`${namespace}.clause.state`" :model-value="clause.value" :options="stateOptions" @update:model-value="setValue(index, $event)" />
        <GcSelect surface="sunken" v-else-if="clause.field === 'hasConflict' || clause.field === 'isStacked'" :data-ui="`${namespace}.clause.boolean`" :model-value="clause.value" :options="booleanOptions" @update:model-value="setValue(index, $event)" />
        <GcTextInput
          v-else
          type="text"
          surface="sunken"
          :data-ui="`${namespace}.clause.value`"
          :model-value="clause.value"
          :maxlength="SAVED_PR_VIEW_CLAUSE_TEXT_MAX_CHARS"
          spellcheck="false"
          :placeholder="SAVED_PR_VIEW_COPY.conditionValuePlaceholder"
          @update:model-value="setValue(index, $event)"
        />
      </GcFormField>
      <GcFormField class="clause-builder-negated" :label="SAVED_PR_VIEW_COPY.negateCondition" inline>
        <GcCheckbox :label="SAVED_PR_VIEW_COPY.negateCondition" :data-ui="`${namespace}.clause.negated`" :model-value="clause.negated === true" @update:model-value="setNegated(index, $event)" />
      </GcFormField>
      <GcButton size="micro" variant="ghost" type="button" :data-ui="`${namespace}.clause.remove`" :aria-label="SAVED_PR_VIEW_COPY.removeCondition" @click="removeClause(index)">{{ SAVED_PR_VIEW_COPY.removeCondition }}</GcButton>
    </div>
    <GcButton type="button" :data-ui="`${namespace}.add-clause`" @click="addClause">{{ SAVED_PR_VIEW_COPY.addCondition }}</GcButton>
  </fieldset>
</template>

<style scoped>
.clause-builder { display: flex; flex-direction: column; gap: var(--gc-size-6); min-width: 0; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-8); }
.clause-builder legend { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.clause-builder-clause { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); }
.clause-builder-control { flex: 1; min-width: 0; }
.clause-builder-negated { display: flex; align-items: center; gap: var(--gc-size-4); font-size: var(--gc-size-10); }
</style>
