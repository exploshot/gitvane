<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { computed, ref, watch } from 'vue'
import { commands } from '@/types/generated/bindings'
import type { MessageInsights, MessageUnavailableReason, MessageWarning } from '@/types/generated/bindings'

import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcCouplingWarnings from '@/components/organisms/GcCouplingWarnings.vue'
import { useCommitIdentity } from '@/composables/useCommitIdentity'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { COMMIT_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { MESSAGE_INSIGHTS_DEBOUNCE_MS, MESSAGE_INSIGHTS_RETRY_MS, REPOSITORY_COMMAND_COPY as copy } from '@/constants/repositoryCommands'
import { COUPLING_RENAMED_FILE_KIND, COUPLING_STAGED_IGNORED } from '@/constants/repositoryCoupling'
import { couplingFilePaths } from '@/utils/repositoryCoupling'
import { errorMessage, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { COMMIT_DRAFT_SUSPENSION_NONE, COMMIT_DRAFT_SUSPENSION_STEP } from '@/constants/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore, type CommitDraftInput, type TabId } from '@/stores/workspace'

interface CommitDraftOwner { key: TabId, path: string }
const TICKET_PREFIX = /^(?:\[[A-Z0-9]{2,12}-[0-9]+\]|\([A-Z0-9]{2,12}-[0-9]+\)|[A-Z0-9]{2,12}-[0-9]+):?[ \t]+/

function ticketPrefix(subject: string): string {
  return TICKET_PREFIX.exec(subject)?.[0] ?? ''
}

const props = withDefaults(defineProps<{ active?: boolean }>(), { active: true })
const emit = defineEmits<{ committed: [] }>()
const repository = useRepositoryStore()
const tasks = useBackgroundTasksStore()
const workspace = useWorkspaceStore()
const actions = useRepositoryCommands()
const { pending, busy, stagedCount } = actions
useStoreStatusTask({ kind: 'component-progress', active: () => pending.value,
  repoPath: () => repository.repoPath, subject: () => copy.working })
const identity = useCommitIdentity()
const { name, email, editing, loading: identityLoading, missing, error: identityError, errorCode: identityErrorCode, cancelled: identityCancelled, overridden } = identity
useStoreStatusTask({ kind: 'component-progress', active: () => identityLoading.value,
  repoPath: () => repository.repoPath, subject: () => copy.loadingIdentity,
  cancelled: () => identityCancelled.value,
  failure: () => identityError.value, failureCode: () => identityErrorCode.value })
const summary = ref('')
const insights = ref<MessageInsights | null>(null)
const insightsUnavailable = ref<MessageUnavailableReason | null>(null)
const insightsError = ref<string | null>(null)
const insightsLoading = ref(false)
const insightsSuperseded = ref(false)
useStoreStatusTask({ kind: 'component-progress', active: () => insightsLoading.value,
  repoPath: () => repository.repoPath, subject: () => copy.loadingMessageInsights,
  cancelled: () => insightsSuperseded.value,
  failure: () => insightsError.value })
const suggestion = computed(() => {
  const report = insights.value
  if (report?.availability !== 'available' || !report.conventional || report.suggestedType === null) return null
  return report.suggestedType
})
const messageWarnings = computed(() => insights.value?.warnings ?? [])
function warningText(warning: MessageWarning): string {
  switch (warning) {
    case 'subjectTooLong': {
      const limit = insights.value?.subjectLimit
      return limit == null ? copy.messageSubjectTooLongGeneric : copy.messageSubjectTooLong(limit)
    }
    case 'expectedConventional': return copy.messageExpectedConventional
    case 'expectedTicketPrefix': return copy.messageExpectedTicketPrefix
    case 'expectedTicketSuffix': return copy.messageExpectedTicketSuffix
  }
}
tasks.observeNotices(() => messageWarnings.value, warnings => warnings.map(warning => ({
  kind: 'warning', start: { kind: 'component-progress', repoPath: repository.repoPath,
    subject: copy.loadingMessageInsights, identityKey: warning }, message: warningText(warning),
})))
tasks.observeNotices(() => insightsUnavailable.value, reason => reason === null ? [] : [{
  kind: 'warning', start: { kind: 'component-progress', repoPath: repository.repoPath,
    subject: copy.loadingMessageInsights, identityKey: reason }, message: copy.messageInsightsUnavailable,
}])
const description = ref('')
const amend = ref(false)
const amendHeadSha = ref<string | null>(null)
const amendStale = ref(false)
const optionsOpen = ref(false)
const summaryInput = ref<InstanceType<typeof GcTextInput> | null>(null)
const message = computed(() => description.value.trim()
  ? `${summary.value.trim()}\n\n${description.value.trim()}` : summary.value.trim())
const headSha = computed(() => repository.status?.headSha ?? null)
const stagedPaths = computed(() => couplingFilePaths(repository.status?.entries
  .filter(entry => !COUPLING_STAGED_IGNORED.has(entry.indexStatus))
  .map(entry => ({ path: entry.path, previousPath: entry.origPath,
    renamed: entry.indexStatus === COUPLING_RENAMED_FILE_KIND })) ?? []))
const amendUnknownTarget = computed(() => amend.value && headSha.value === null)
const amendBlocked = computed(() => amend.value && (amendStale.value || amendUnknownTarget.value))
tasks.observeNotices(() => amend.value, enabled => enabled ? [{
  kind: 'warning', start: { kind: 'component-progress', repoPath: repository.repoPath,
    subject: copy.amend, identityKey: 'amend' }, message: copy.amendWarning,
}] : [])
tasks.observeNotices(() => amendStale.value, stale => stale ? [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: repository.repoPath,
    subject: copy.amend, identityKey: 'stale' }, message: copy.amendHeadChanged,
}] : [])
tasks.observeNotices(() => amendUnknownTarget.value, unknown => unknown ? [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: repository.repoPath,
    subject: copy.amend, identityKey: 'unknown' }, message: copy.amendHeadUnknown,
}] : [])
const commitBlocked = computed(() => !props.active || busy.value || identityLoading.value || amendBlocked.value
  || (!amend.value && stagedCount.value === 0) || !summary.value.trim() || !name.value.trim() || !email.value.trim())
// see NGG-136: retention is tab-scoped; a composer whose live tab does not yet
// own the loaded repository keeps no draft.
const draftOwner = computed<CommitDraftOwner | null>(() => {
  const key = repository.activeTabId
  const path = repository.repoPath
  if (key === null || path === null) return null
  return workspace.commitDraftOwner(key, path) ? { key, path } : null
})
let suspended = COMMIT_DRAFT_SUSPENSION_NONE
let synced: CommitDraftOwner | null = null

function sameOwner(one: CommitDraftOwner | null, other: CommitDraftOwner | null): boolean {
  return one?.key === other?.key && one?.path === other?.path
}
// see NGG-136: identity defaults and post-commit cleanup never bump a revision.
function withSuspended(change: () => void): void {
  suspended += COMMIT_DRAFT_SUSPENSION_STEP
  try { change() } finally { suspended -= COMMIT_DRAFT_SUSPENSION_STEP }
}
function draftInput(path: string): CommitDraftInput {
  return {
    repoPath: path, summary: summary.value, description: description.value,
    amend: amend.value, amendHeadSha: amendHeadSha.value, amendStale: amendStale.value,
    authorOverride: overridden.value ? { name: name.value, email: email.value } : null,
  }
}
function persistDraft(): number | null {
  const owner = draftOwner.value
  if (!props.active || suspended !== COMMIT_DRAFT_SUSPENSION_NONE || owner === null) return null
  return workspace.setCommitDraft(owner.key, draftInput(owner.path))
}
function reconcileAmend(): void {
  const owner = draftOwner.value
  if (!props.active || owner === null || !sameOwner(owner, synced)) return
  if (!amend.value || amendHeadSha.value === null || headSha.value === null
    || headSha.value === amendHeadSha.value) return
  amendStale.value = true
  const record = workspace.commitDraftFor(owner.key, owner.path)
  if (record === null || !record.amend || record.amendHeadSha !== amendHeadSha.value || record.amendStale) return
  workspace.setCommitDraft(owner.key, { ...record, amendStale: true })
}
function clearLocalDraft(): void {
  withSuspended(() => {
    summary.value = ''
    description.value = ''
    amend.value = false
    amendHeadSha.value = null
    amendStale.value = false
    if (!overridden.value) return
    identity.clearOverride()
    void identity.load()
  })
}
function hydrate(): void {
  const owner = draftOwner.value
  const record = owner === null ? null : workspace.commitDraftFor(owner.key, owner.path)
  withSuspended(() => {
    summary.value = record?.summary ?? ''
    description.value = record?.description ?? ''
    amend.value = record?.amend ?? false
    amendHeadSha.value = record?.amendHeadSha ?? null
    amendStale.value = record?.amendStale ?? false
    optionsOpen.value = record?.authorOverride != null
    if (record?.authorOverride != null) identity.applyOverride(record.authorOverride.name, record.authorOverride.email)
    else identity.clearOverride()
  })
  synced = owner
}

watch(() => [props.active, repository.activeTabId, repository.repoPath,
  draftOwner.value?.key ?? null, draftOwner.value?.path ?? null] as const, (current, previous) => {
  if (previous && current.every((value, index) => value === previous[index])) return
  hydrate()
}, { immediate: true, flush: 'sync' })
// see NGG-136: a confirmed commit clears the record from outside this instance;
// any composer still showing that exact draft follows the store.
watch(() => {
  const owner = draftOwner.value
  return owner === null ? null : workspace.commitDrafts[owner.key] ?? null
}, record => {
  const owner = draftOwner.value
  if (owner === null || !sameOwner(owner, synced)) return
  if (record !== null && record.repoPath === owner.path) return
  clearLocalDraft()
}, { flush: 'sync' })
watch(() => [props.active, repository.repoPath, repository.activeTabId, repository.activeTabEpoch, repository.loadGeneration] as const,
  (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    if (props.active) void identity.load()
    else identity.reset()
  }, { immediate: true, flush: 'sync' })
watch(() => [props.active, repository.repoPath, repository.loadState, summary.value,
  repository.loadGeneration, repository.status?.entries.map(entry => [entry.path, entry.indexStatus])] as const,
  ([active, path, state, subject], previous, onCleanup) => {
    const retainedUnavailable = previous?.[1] === path
      ? insightsUnavailable.value ?? (insights.value?.availability === 'unavailable'
        ? insights.value.unavailableReason : null) : null
    insights.value = null
    insightsUnavailable.value = active ? retainedUnavailable : null
    if (!active || previous?.[1] !== path) insightsError.value = null
    if (!active) return
    if (path === null || state === 'error') {
      insightsUnavailable.value = 'repository'
      return
    }
    if (state !== 'ready') return
    const repoPath = path
    let cancelled = false
    let timer: ReturnType<typeof setTimeout> | null = null
    async function load(): Promise<void> {
      insightsSuperseded.value = false
      insightsError.value = null
      insightsLoading.value = true
      let retryScheduled = false
      try {
        const response = await commands.getMessageInsights(repoPath, subject.trim() || null)
        if (cancelled) return
        if (response.status === 'ok') {
          insights.value = response.data
          insightsError.value = null
          insightsUnavailable.value = response.data.availability === 'unavailable'
            ? response.data.unavailableReason ?? 'readFailure' : null
          if (response.data.availability === 'indexing') {
            retryScheduled = true
            timer = setTimeout(() => { void load() }, MESSAGE_INSIGHTS_RETRY_MS)
          }
        } else {
          if (isNonFailureOperation(response.error) || isTransientBusy(response.error)) {
            retryScheduled = true
            timer = setTimeout(() => { void load() }, MESSAGE_INSIGHTS_RETRY_MS)
            return
          }
          insightsUnavailable.value = null
          insightsError.value = response.error.message
        }
      } catch (reason: unknown) {
        if (!cancelled) {
          if (isNonFailureOperation(reason) || isTransientBusy(reason)) {
            retryScheduled = true
            timer = setTimeout(() => { void load() }, MESSAGE_INSIGHTS_RETRY_MS)
          } else { insightsUnavailable.value = null; insightsError.value = errorMessage(reason, copy.messageInsightsUnavailable) }
        }
      } finally {
        if (!cancelled && !retryScheduled) insightsLoading.value = false
      }
    }
    timer = setTimeout(() => { void load() }, subject ? MESSAGE_INSIGHTS_DEBOUNCE_MS : 0)
    onCleanup(() => {
      cancelled = true
      if (timer !== null) clearTimeout(timer)
      insightsSuperseded.value = true
      insightsLoading.value = false
    })
  }, { immediate: true })
watch(editing, value => { if (value) optionsOpen.value = true }, { flush: 'sync' })
watch(() => [headSha.value, draftOwner.value?.key, draftOwner.value?.path, props.active],
  reconcileAmend, { immediate: true, flush: 'post' })
function toggleOptions(event: Event): void {
  if (event.target instanceof HTMLDetailsElement) optionsOpen.value = event.target.open
}
function onDraftInput(): void { persistDraft() }
function applySuggestion(): void {
  const type = suggestion.value
  if (type === null) return
  const scope = insights.value?.suggestedScope
  const subject = summary.value.trim()
  const ticket = ticketPrefix(subject)
  summary.value = `${ticket}${type}${scope ? `(${scope})` : ''}: ${subject.slice(ticket.length)}`
  persistDraft()
  summaryInput.value?.focus()
}
function onAuthorInput(): void {
  if (!identity.markOverride()) return
  persistDraft()
}
function onAmendChange(value: boolean): void {
  amend.value = value
  amendHeadSha.value = value ? headSha.value : null
  amendStale.value = false
  persistDraft()
}
function retargetAmend(): void {
  if (headSha.value === null) return
  amendHeadSha.value = headSha.value
  amendStale.value = false
  persistDraft()
}
async function commit(): Promise<void> {
  if (!props.active || !summary.value.trim() || amendBlocked.value) return
  if (!actions.canCommitStaged(amend.value)) return
  const owner = draftOwner.value
  const revision = persistDraft()
  if (identityLoading.value) {
    await identity.settle()
    if (!sameOwner(draftOwner.value, owner) || (owner !== null
      && workspace.commitDrafts[owner.key]?.revision !== revision)) return
  }
  if (!props.active || identityLoading.value || !summary.value.trim() || amendBlocked.value) return
  const receipt = owner === null || revision === null
    ? undefined : () => { workspace.clearCommitDraft(owner.key, owner.path, revision) }
  if (!await actions.commit(message.value, name.value, email.value, amend.value, receipt)) return
  if (receipt === undefined && sameOwner(draftOwner.value, owner)) clearLocalDraft()
  optionsOpen.value = false
  emit('committed')
}
function onKeydown(event: KeyboardEvent): void {
  if (!matchesKeyboardShortcut(event, COMMIT_SHORTCUT, true)) return
  event.preventDefault()
  if (!commitBlocked.value) void commit()
}
function focus(): void { summaryInput.value?.focus() }
defineExpose({ focus })
</script>

<template>
  <form class="commit-composer" :aria-label="copy.commit" @submit.prevent="commit" @keydown="onKeydown">
    <p v-if="stagedCount > 0">{{ copy.stagedFiles(stagedCount) }}</p>
    <GcCouplingWarnings v-if="stagedPaths.length > 0" :repo-path="repository.repoPath"
      :paths="stagedPaths" context="commit" />
    <GcEmptyState v-if="stagedCount === 0 && !amend" icon="file" :line="copy.noStaged" />
    <GcFormField required :label="copy.summary"><GcTextInput ref="summaryInput" v-model="summary" data-ui="commit.summary" required :disabled="pending || !active" @input="onDraftInput" /></GcFormField>
    <div v-if="suggestion" data-ui="commit.suggestion">
      <span>{{ copy.messageSuggestion(suggestion, insights?.suggestedScope ?? null) }}</span>
      <GcButton size="sm" type="button" :disabled="pending || !active" @click="applySuggestion">{{ copy.applyMessageSuggestion }}</GcButton>
    </div>
    <GcFormField v-if="stagedCount > 0 || description.length > 0" :label="copy.description"><GcTextarea v-model="description" data-ui="commit.description" rows="3" :disabled="pending || !active" @input="onDraftInput" /></GcFormField>
    <GcFormField class="checkbox" :label="copy.amend" inline><GcCheckbox :model-value="amend" data-ui="commit.amend" :label="copy.amend" :disabled="pending || !active || (!repository.status?.headSha && !amend)" @update:model-value="onAmendChange" /></GcFormField>
    <GcButton size="sm" v-if="amendStale" type="button" data-ui="commit.amendRetarget" :disabled="pending || !active || !repository.status?.headSha" @click="retargetAmend">{{ copy.amendRetarget }}</GcButton>
    <p v-else-if="!editing && name && email" data-ui="commit.identity">{{ copy.identity(name, email) }}</p>
    <details :open="optionsOpen" @toggle="toggleOptions">
      <summary>{{ copy.commitOptions }}</summary>
      <p v-if="missing">{{ copy.identityMissing }}</p>
      <GcButton size="sm" v-if="!editing" type="button" data-ui="commit.editIdentity" :disabled="pending || identityLoading || !active" @click="editing = true">{{ copy.editIdentity }}</GcButton>
      <div v-else class="author-fields">
        <GcFormField required :label="copy.authorName"><GcTextInput v-model="name" data-ui="commit.authorName" required :disabled="pending || identityLoading || !active" @input="onAuthorInput" /></GcFormField>
        <GcFormField required :label="copy.authorEmail"><GcTextInput v-model="email" data-ui="commit.authorEmail" type="email" required :disabled="pending || identityLoading || !active" @input="onAuthorInput" /></GcFormField>
      </div>
      <p>{{ copy.authorHint }}</p>

    </details>
    <GcButton size="sm" class="self-stretch" data-ui="commit.submit" type="submit" :disabled="commitBlocked">{{ amend ? copy.amend : copy.commit }}</GcButton>
  </form>
</template>

<style scoped>
.commit-composer { display: flex; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-12); color: var(--gc-tx); }
label { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; }
input, textarea { width: 100%; min-width: 0; padding: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); }
textarea { resize: vertical; }
.author-fields { display: grid; grid-template-columns: minmax(0,1fr) minmax(0,1fr); gap: var(--gc-size-8); }
.checkbox { flex-direction: row; align-items: center; }
.checkbox input { width: auto; }
p { color: var(--gc-tx2); overflow-wrap: anywhere; font-size: var(--gc-size-11); }
pre { white-space: pre-wrap; overflow-wrap: anywhere; color: var(--gc-tx2); }
button, summary { cursor: pointer; }
input:focus-visible, textarea:focus-visible, summary:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
</style>
