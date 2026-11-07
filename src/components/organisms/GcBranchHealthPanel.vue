<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import { computed, ref, watch } from 'vue'

import { BRANCH_HEALTH_BUSY_BLOCKERS, BRANCH_HEALTH_COPY as copy, DEFAULT_STALE_AFTER_DAYS, MAX_STALE_AFTER_DAYS, MIN_STALE_AFTER_DAYS } from '@/constants/branchHealth'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import type { StatusTone } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { commands } from '@/api/ipcCommands'
import type { BranchHealthRow, BranchHygieneEntry, BranchHygieneReport } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null; active: boolean }>()
const emit = defineEmits<{ openGraph: [sha: string] }>()
const repository = useRepositoryStore()
const backgroundTasks = useBackgroundTasksStore()
const localBranches = computed(() => repository.branches.filter(branch => branch.kind === 'localBranch'))
const selectedBase = ref('')
const baseRef = computed(() => (localBranches.value.some(branch => branch.fullName === selectedBase.value) ? selectedBase.value : '')
  || localBranches.value.find(branch => branch.isHead)?.fullName
  || localBranches.value[0]?.fullName || '')
const staleAfterDays = ref(DEFAULT_STALE_AFTER_DAYS)
const staleDraft = ref(String(DEFAULT_STALE_AFTER_DAYS))
const report = ref<BranchHygieneReport | null>(null)
const state = ref<'idle' | 'loading' | 'ready' | 'unavailable'>('idle')
const classificationFailure = ref<string | null>(null)
const requestKey = ref<string | null>(null)
const selected = ref(new Set<string>())
const confirming = ref(false)
const deleting = ref(false)
let requestId = 0

useStoreStatusTask({ kind: 'component-progress',
  status: () => {
    const currentKey = JSON.stringify([props.repoPath, baseRef.value, staleAfterDays.value])
    const current = props.active && requestKey.value === currentKey && state.value === 'loading'
    return { state: current, error: classificationFailure.value,
      cancelled: !props.active || requestKey.value !== currentKey }
  }, repoPath: () => props.repoPath, subject: () => copy.heading,
  identityKey: () => JSON.stringify([baseRef.value, staleAfterDays.value]) })

const entries = computed(() => new Map(report.value?.entries.map(entry => [entry.branchName, entry]) ?? []))
const rows = computed(() => report.value?.health?.rows ?? [])
const selectedEntries = computed(() => rows.value.flatMap(row => {
  if (row.protected || !selected.value.has(row.branchName)) return []
  const entry = entries.value.get(row.branchName)
  return entry === undefined || !canDelete(entry) ? [] : [entry]
}))
const eligibleCount = computed(() => rows.value.filter(removable).length)

function canDelete(entry: BranchHygieneEntry, baseRefName = report.value?.baseRefName): boolean {
  const safeVerdict = entry.verdict.kind === 'landed' || entry.verdict.kind === 'superseded'
    || (entry.verdict.kind === 'gone' && entry.verdict.content.kind === 'landed'
      && entry.verdict.uniqueContent === null)
  return entry.tipOid !== null && !entry.isHead && entry.worktrees.length === 0
    && entry.worktree === null && entry.worktreePaths.length === 0
    && `${LOCAL_BRANCH_REF_PREFIX}${entry.branchName}` !== baseRefName
    && safeVerdict
}

function toggle(name: string): void {
  const next = new Set(selected.value)
  if (next.has(name)) next.delete(name)
  else next.add(name)
  selected.value = next
  confirming.value = false
}

function removable(row: BranchHealthRow): boolean {
  const entry = entries.value.get(row.branchName)
  return !row.protected && entry !== undefined && canDelete(entry)
}

function disabledReason(row: BranchHealthRow): string | undefined {
  if (removable(row)) return undefined
  return row.protected ? rowStatus(row) : copy.notEligible
}

function commitStaleDays(): void {
  const draft = staleDraft.value.trim()
  const days = Number(draft)
  if (!/^\d+$/.test(draft) || !Number.isInteger(days)
    || days < MIN_STALE_AFTER_DAYS || days > MAX_STALE_AFTER_DAYS) {
    staleDraft.value = String(staleAfterDays.value)
    repository.reportInvalidBranchHealthDays(props.repoPath)
    return
  }
  staleDraft.value = String(days)
  staleAfterDays.value = days
  useMessagesStore().dismissKey(`branch-health:${props.repoPath}:days`)
}

function openGraph(sha: string | null): void {
  if (sha !== null) emit('openGraph', sha)
}

function rowStatus(row: BranchHealthRow): string {
  const entry = entries.value.get(row.branchName)
  if (row.protected) return entry !== undefined && (entry.isHead || entry.worktree !== null
    || entry.worktrees.length > 0 || entry.worktreePaths.length > 0) ? copy.worktreeProtected : copy.protected
  if (row.reason === 'unknown' || row.reason === 'stale' || row.reason === 'diverged') return copy.reason[row.reason]
  return row.stale ? copy.reason.stale : copy.reason[row.reason]
}
function rowTone(row: BranchHealthRow): StatusTone {
  if (row.protected) return 'neutral'
  if (row.reason === 'unknown') return 'neutral'
  if (row.stale || row.reason === 'diverged') return 'danger'
  if (row.reason === 'merged') return 'success'
  return 'warning'
}

async function load(): Promise<void> {
  const id = ++requestId
  selected.value = new Set()
  confirming.value = false
  report.value = null
  classificationFailure.value = null
  const path = props.repoPath
  const base = baseRef.value
  const days = staleAfterDays.value
  if (!props.active || path === null || base === '' || !Number.isInteger(days)
    || days < MIN_STALE_AFTER_DAYS || days > MAX_STALE_AFTER_DAYS) {
    state.value = 'unavailable'
    return
  }
  requestKey.value = JSON.stringify([path, base, days])
  state.value = 'loading'
  try {
    const result = await commands.classifyBranchHygiene(path, base, days)
    if (id !== requestId) return
    if (result.status === 'error' || result.data.health === null || result.data.health === undefined) {
      classificationFailure.value = result.status === 'error' ? result.error.message : copy.unavailable
      state.value = 'unavailable'
      return
    }
    report.value = result.data
    state.value = 'ready'
  } catch (reason) {
    if (id !== requestId) return
    classificationFailure.value = errorMessage(reason, copy.unavailable)
    state.value = 'unavailable'
  }
}

watch(() => [props.repoPath, localBranches.value] as const, ([, branches]) => {
  if (!branches.some(branch => branch.fullName === selectedBase.value)) {
    selectedBase.value = branches.find(branch => branch.isHead)?.fullName || branches[0]?.fullName || ''
  }
}, { immediate: true })
watch(() => [props.active, props.repoPath, baseRef.value, staleAfterDays.value, repository.loadGeneration] as const,
  () => { void load() }, { immediate: true })

async function deleteSelected(): Promise<void> {
  const path = props.repoPath
  const current = report.value
  if (!confirming.value || deleting.value || path === null || current === null) return
  const candidates = selectedEntries.value
  confirming.value = false
  deleting.value = true
  try {
    for (const entry of candidates) {
      if (props.repoPath !== path) return
      if (entry.tipOid === null || !canDelete(entry, current.baseRefName)) return
      const result = await commands.removeBranchAndWorktree(path, current.baseRef, {
        branchName: entry.branchName, observedTipOid: entry.tipOid, observedVerdict: entry.verdict,
      })
      if (result.status === 'error') {
        const blocker = BRANCH_HEALTH_BUSY_BLOCKERS.get(result.error.code)
        const start = { kind: 'component-progress', repoPath: path, subject: copy.cleanup,
          identityKey: entry.branchName } as const
        if (blocker === undefined) {
          backgroundTasks.recordFailure(start, result.error.message, null)
          break
        }
        backgroundTasks.warn(start, copy.skippedBusy(entry.branchName, blocker))
      }
    }
    await repository.refreshRepository()
    await load()
  } catch (reason) {
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path, subject: copy.cleanup,
      identityKey: baseRef.value }, errorMessage(reason, copy.mutationFailed), null)
  } finally {
    deleting.value = false
  }
}
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col gap-gc-12 overflow-auto p-gc-16" :aria-label="copy.heading" data-ui="branch-health">
    <header class="flex flex-wrap items-center justify-between gap-gc-16 pb-gc-4">
      <div class="min-w-0">
        <h2 class="text-gc-18 font-semibold text-tx">{{ copy.heading }}</h2>
        <p class="mt-gc-4 text-gc-12 text-tx3">{{ copy.hint }}</p>
      </div>
      <GcToolbar :label="copy.heading">
        <template #start>
        <GcFormField inline class="flex items-center gap-gc-6 text-gc-11 text-tx2" :label="copy.base">
          <GcSelect v-model="selectedBase" variant="settings" :aria-label="copy.base" :disabled="deleting" class="branch-health-base">
            <option v-for="branch in localBranches" :key="branch.fullName" :value="branch.fullName">{{ branch.name }}</option>
          </GcSelect>
        </GcFormField>
        <GcFormField inline class="flex items-center gap-gc-6 text-gc-11 text-tx2" :label="copy.staleAfter">
          <span class="branch-health-days">
            <GcTextInput v-model="staleDraft" type="text" inputmode="numeric" :aria-label="copy.staleAfter" :disabled="deleting"
              @blur="commitStaleDays" @keydown.enter.prevent="commitStaleDays" />
            <span aria-hidden="true">{{ copy.daysUnit }}</span>
          </span>
        </GcFormField>
        <GcIconButton icon="refresh" bordered :label="copy.refresh" :disabled="deleting || state === 'loading'"
          class="branch-health-refresh" data-ui="branch-health.refresh" @click="load" />
        </template>
      </GcToolbar>
    </header>
    <div v-if="state === 'unavailable'" />
    <template v-else-if="state === 'ready'">
      <GcSurface variant="island" class="overflow-hidden" data-ui="branch-health.queue">
        <div class="flex flex-wrap items-center gap-gc-8 border-b border-bd2 px-gc-16 py-gc-12">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.cleanup" :count="copy.eligibleCount(eligibleCount)" count-ui="branch-health.eligible-count" />
          <GcButton variant="danger" size="sm" class="ml-auto" data-ui="branch-health.delete-selected"
            :disabled="deleting || selectedEntries.length === 0" @click="confirming = true">{{ copy.deleteSelected(selectedEntries.length) }}</GcButton>
        </div>
        <GcEmptyState v-if="eligibleCount === 0" icon="branch" layout="stage" :line="copy.nothingToClean" :detail="copy.nothingToCleanHint" role="status" />
        <div class="branch-health-table" role="table" :aria-label="copy.cleanup">
          <div class="branch-health-row branch-health-head" role="row">
            <span role="columnheader" :aria-label="copy.selection" />
            <span role="columnheader">{{ copy.branch }}</span>
            <span role="columnheader">{{ copy.status }}</span>
            <span role="columnheader" class="text-right tabular-nums">{{ copy.age }}</span>
            <span role="columnheader" class="text-right tabular-nums">{{ copy.ahead }}</span>
            <span role="columnheader" class="text-right tabular-nums">{{ copy.behind }}</span>
            <span role="columnheader" class="text-right tabular-nums">{{ copy.debt }}</span>
          </div>
          <div v-for="row in rows" :key="row.branchName" class="branch-health-row" role="row">
            <span role="cell"><GcCheckbox :model-value="selected.has(row.branchName)" :label="copy.select(row.branchName)"
              :disabled="deleting || !removable(row)" :title="disabledReason(row)" @update:model-value="toggle(row.branchName)" /></span>
            <div class="min-w-0" role="cell">
              <GcButton unstyled type="button" class="max-w-full min-w-0 rounded-gc-4 px-gc-4 py-gc-2 text-left hover:bg-elev2"
                :aria-label="copy.openGraph(row.branchName)" :title="row.branchName"
                :disabled="row.tipOid === null" @click="openGraph(row.tipOid)"><GcBranchChip :name="row.branchName" /></GcButton>
            </div>
            <GcStatusPill :tone="rowTone(row)" :label="rowStatus(row)" :data-ui="`branch-health.status.${row.branchName}`" role="cell" />
            <span role="cell" class="text-right tabular-nums" :class="{ 'text-tx3': row.ageDays === 0 }">{{ row.ageDays === null ? copy.unknown : copy.days(row.ageDays) }}</span>
            <span role="cell" class="text-right tabular-nums" :class="{ 'text-tx3': row.ahead === 0 }">{{ row.ahead ?? copy.unknown }}</span>
            <span role="cell" class="text-right tabular-nums" :class="{ 'text-tx3': row.behind === 0 }">{{ row.behind ?? copy.unknown }}</span>
            <span role="cell" class="text-right tabular-nums" :class="{ 'text-tx3': row.debt === 0 }">{{ row.debt ?? copy.unknown }}</span>
          </div>
        </div>
      </GcSurface>
      <GcModal v-if="confirming" open role="alertdialog" :title="copy.confirmDelete" @close="confirming = false">
        <p class="text-gc-13">{{ copy.confirm(selectedEntries.length) }}</p>
        <template #actions>
          <GcButton @click="confirming = false">{{ copy.cancel }}</GcButton>
          <GcButton variant="danger" data-ui="branch-health.confirm-delete" :disabled="deleting || selectedEntries.length === 0" @click="deleteSelected">{{ copy.confirmDelete }}</GcButton>
        </template>
      </GcModal>
    </template>
  </section>
</template>

<style scoped>
.branch-health-base { width: var(--gc-size-150); }
.branch-health-days { display: inline-flex; height: var(--gc-size-30); align-items: center; gap: var(--gc-size-5); padding: 0 var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); color: var(--gc-tx3); }
.branch-health-days:focus-within { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.branch-health-days input { width: var(--gc-size-38); border: 0; outline: 0; background: transparent; color: var(--gc-tx); text-align: right; font-size: var(--gc-size-12); font-variant-numeric: tabular-nums; }
.branch-health-refresh { height: var(--gc-size-30); width: var(--gc-size-30); }
.branch-health-table { overflow-x: auto; }
.branch-health-row { display: grid; grid-template-columns: var(--gc-size-34) minmax(var(--gc-size-150),1fr) minmax(var(--gc-size-150),auto) repeat(4,minmax(var(--gc-size-56),auto)); align-items: center; gap: var(--gc-size-8); min-height: var(--gc-size-36); padding: 0 var(--gc-size-10); border-bottom: var(--gc-size-1) solid var(--gc-bd2); font-size: var(--gc-size-12); }
.branch-health-row:last-child { border-bottom: 0; }
.branch-health-row:not(.branch-health-head):hover { background: var(--gc-elev); }
.branch-health-head { color: var(--gc-tx3); background: var(--gc-panel); font-size: var(--gc-size-11); }
.branch-health-row button { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
