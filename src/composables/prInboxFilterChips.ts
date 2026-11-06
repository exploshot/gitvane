import type { SavedPrViewDraftClause } from '@/composables/savedPrViewFilter'
import { PR_INBOX_COPY } from '@/constants/pullRequestInbox'
import {
  SAVED_PR_VIEW_BOOLEAN_OPTIONS,
  SAVED_PR_VIEW_CLAUSE_FIELDS,
  SAVED_PR_VIEW_REPOSITORY_FIELD,
  SAVED_PR_VIEW_STATE_OPTIONS,
} from '@/constants/savedPrViews'

const FIELD_LABELS = new Map(SAVED_PR_VIEW_CLAUSE_FIELDS.map(field => [field.id, field.label]))
const OPTION_LABELS = new Map<SavedPrViewDraftClause['field'], ReadonlyMap<string, string>>([
  ['state', new Map(SAVED_PR_VIEW_STATE_OPTIONS.map(option => [option.id, option.label]))],
  ['hasConflict', new Map(SAVED_PR_VIEW_BOOLEAN_OPTIONS.map(option => [option.id, option.label]))],
  ['isStacked', new Map(SAVED_PR_VIEW_BOOLEAN_OPTIONS.map(option => [option.id, option.label]))],
])
const REPOSITORY_VALUE_SEPARATOR = ', '

export function prInboxClauseChipLabel(
  clause: SavedPrViewDraftClause,
  repositoryLabels: Readonly<Record<string, string>>,
): string {
  const value = clause.field === SAVED_PR_VIEW_REPOSITORY_FIELD
    ? (clause.values ?? []).map(id => repositoryLabels[id] ?? id).join(REPOSITORY_VALUE_SEPARATOR)
    : OPTION_LABELS.get(clause.field)?.get(clause.value) ?? clause.value
  return PR_INBOX_COPY.clauseFilterChip(FIELD_LABELS.get(clause.field) ?? clause.field, value, clause.negated === true)
}
