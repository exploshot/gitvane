<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, ref, watch } from 'vue'

import { BRANCH_HEALTH_COPY as copy, BRANCH_HEALTH_LOCAL_REF_PREFIX, BRANCH_HEALTH_SKELETON_ROWS, DEFAULT_STALE_AFTER_DAYS, MAX_STALE_AFTER_DAYS, MIN_STALE_AFTER_DAYS } from '@/constants/branchHealth'
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcSettingsCheckbox from '@/components/atoms/GcSettingsCheckbox.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import type { StatusTone } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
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
const report = ref<BranchHygieneReport | null>(null)
const state = ref<'idle' | 'loading' | 'ready' | 'unavailable'>('idle')
const selected = ref(new Set<string>())
const confirming = ref(false)
const deleting = ref(false)
const invalidDays = ref(false)
let requestId = 0

const entries = computed(() => new Map(report.value?.entries.map(entry => [entry.branchName, entry]) ?? []))
const rows = computed(() => report.value?.health?.rows ?? [])
const selectedEntries = computed(() => rows.value.flatMap(row => {
  if (!selected.value.has(row.branchName)) return []
  const entry = entries.value.get(row.branchName)
  return entry === undefined || !canDelete(entry) ? [] : [entry]
}))

function canDelete(entry: BranchHygieneEntry, baseRefName = report.value?.baseRefName): boolean {
  const safeVerdict = entry.verdict.kind === 'landed' || entry.verdict.kind === 'superseded'
    || (entry.verdict.kind === 'gone' && entry.verdict.content.kind === 'landed'
      && entry.verdict.uniqueContent === null)
  return entry.tipOid !== null && !entry.isHead && entry.worktrees.length === 0
    && entry.worktree === null && entry.worktreePaths.length === 0
    && `${BRANCH_HEALTH_LOCAL_REF_PREFIX}${entry.branchName}` !== baseRefName
    && safeVerdict
}

function toggle(name: string): void {
  const next = new Set(selected.value)
  if (next.has(name)) next.delete(name)
  else next.add(name)
  selected.value = next
  confirming.value = false
}

function removable(name: string): boolean {
  const entry = entries.value.get(name)
  return entry !== undefined && canDelete(entry)
}

function openGraph(sha: string | null): void {
  if (sha !== null) emit('openGraph', sha)
}

function rowStatus(row: BranchHealthRow): string {
  const entry = entries.value.get(row.branchName)
  if (row.protected) return entry !== undefined && entry.worktrees.length > 0 ? copy.worktreeProtected : copy.protected
  if (row.reason === 'unknown' || row.reason === 'stale' || row.reason === 'diverged') return copy.reason[row.reason]
  return row.stale ? copy.reason.stale : copy.reason[row.reason]
}
function rowTone(row: BranchHealthRow): StatusTone {
  if (row.protected) return 'neutral'
  if (row.reason === 'unknown') return 'draft'
  if (row.stale || row.reason === 'diverged') return 'failed'
  if (row.reason === 'merged') return 'passed'
  return 'running'
}

async function load(): Promise<void> {
  const id = ++requestId
  selected.value = new Set()
  confirming.value = false
  report.value = null
  const path = props.repoPath
  const base = baseRef.value
  const days = staleAfterDays.value
  if (!props.active || path === null || base === '' || !Number.isInteger(days)
    || days < MIN_STALE_AFTER_DAYS || days > MAX_STALE_AFTER_DAYS) {
    state.value = 'unavailable'
    return
  }
  state.value = 'loading'
  try {
    const result = await commands.classifyBranchHygiene(path, base, days)
    if (id !== requestId) return
    if (result.status === 'error' || result.data.health === null || result.data.health === undefined) {
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path, subject: copy.heading,
        identityKey: base }, result.status === 'error' ? result.error.message : copy.unavailable, null)
      state.value = 'unavailable'
      return
    }
    report.value = result.data
    state.value = 'ready'
  } catch (reason) {
    if (id !== requestId) return
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path, subject: copy.heading,
      identityKey: base }, errorMessage(reason, copy.unavailable), null)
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
        backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path, subject: copy.cleanup,
          identityKey: entry.branchName }, result.error.message, null)
        break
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
    <header class="flex flex-wrap items-center gap-gc-12">
      <h2 class="text-gc-18 font-semibold">{{ copy.heading }}</h2>
      <label class="flex items-center gap-gc-6 text-gc-12 text-tx2">{{ copy.base }}
        <GcSelect v-model="selectedBase" size="compact" :aria-label="copy.base" :disabled="deleting">
          <option v-for="branch in localBranches" :key="branch.fullName" :value="branch.fullName">{{ branch.name }}</option>
        </GcSelect>
      </label>
      <div class="branch-health-numeric"><GcNumericSetting id="branch-health-days" :label="copy.staleAfter" :value="staleAfterDays" :default-value="DEFAULT_STALE_AFTER_DAYS" :min="MIN_STALE_AFTER_DAYS" :max="MAX_STALE_AFTER_DAYS" unit="count" :disabled="deleting" @change="staleAfterDays = $event; invalidDays = false" @invalid="invalidDays = true" /></div>
      <GcButton size="sm" :disabled="deleting" @click="load">{{ copy.retry }}</GcButton>
    </header>
    <p v-if="invalidDays" role="alert" class="text-gc-11 text-red">{{ copy.invalidDays }}</p>
    <div v-if="state === 'loading'" role="status" :aria-label="copy.loading" class="branch-health-skeleton">
      <div v-for="index in BRANCH_HEALTH_SKELETON_ROWS" :key="index" class="branch-health-skeleton-row"><span /><span /><span /><span /></div>
    </div>
    <div v-else-if="state === 'unavailable'" />
    <GcEmptyState v-else-if="state === 'ready' && rows.length === 0" icon="branch" :line="copy.empty" role="status" />
    <template v-else-if="state === 'ready'">
      <h3 class="text-gc-14 font-semibold">{{ copy.cleanup }}</h3>
      <div class="branch-health-table" role="table" :aria-label="copy.cleanup">
        <div class="branch-health-row branch-health-head" role="row">
          <span role="columnheader" :aria-label="copy.selection" /> <span role="columnheader">{{ copy.branch }}</span> <span role="columnheader">{{ copy.status }}</span> <span role="columnheader">{{ copy.age }}</span> <span role="columnheader">{{ copy.ahead }}</span> <span role="columnheader">{{ copy.behind }}</span> <span role="columnheader">{{ copy.debt }}</span>
        </div>
        <div v-for="row in rows" :key="row.branchName" class="branch-health-row" role="row">
          <span role="cell"><GcSettingsCheckbox :model-value="selected.has(row.branchName)" :label="copy.select(row.branchName)"
            :disabled="deleting || !removable(row.branchName)" @update:model-value="toggle(row.branchName)" /></span>
          <div class="min-w-0" role="cell">
            <GcButton unstyled type="button" class="text-ac hover:underline" :aria-label="copy.openGraph(row.branchName)"
              :disabled="row.tipOid === null" @click="openGraph(row.tipOid)">{{ row.branchName }}</GcButton>
          </div>
          <GcStatusPill :tone="rowTone(row)" :label="rowStatus(row)" :data-ui="`branch-health.status.${row.branchName}`" role="cell" />
          <span role="cell">{{ row.ageDays === null ? copy.unknown : copy.days(row.ageDays) }}</span>
          <span role="cell">{{ row.ahead ?? copy.unknown }}</span>
          <span role="cell">{{ row.behind ?? copy.unknown }}</span>
          <span role="cell">{{ row.debt ?? copy.unknown }}</span>
        </div>
      </div>
      <GcButton variant="danger" size="sm" data-ui="branch-health.delete-selected" :disabled="deleting || selectedEntries.length === 0" @click="confirming = true">{{ copy.deleteSelected }}</GcButton>
      <GcModal v-if="confirming" open role="alertdialog" :title="copy.confirmDelete" @close="confirming = false">
        <p class="text-gc-13">{{ copy.confirm(selectedEntries.length) }}</p>
        <div class="mt-gc-12 flex justify-end gap-gc-8">
          <GcButton @click="confirming = false">{{ copy.cancel }}</GcButton>
          <GcButton variant="danger" data-ui="branch-health.confirm-delete" :disabled="deleting || selectedEntries.length === 0" @click="deleteSelected">{{ copy.confirmDelete }}</GcButton>
        </div>
      </GcModal>
    </template>
  </section>
</template>

<style scoped>
.branch-health-numeric :deep(.gc-settings-row) { flex-wrap: nowrap; gap: var(--gc-size-6); padding: 0; border: 0; }
.branch-health-numeric :deep(.gc-settings-row > div:first-child) { flex: none; }
.branch-health-numeric :deep(.gc-settings-range-hint) { display: none; }
.branch-health-table { overflow-x: auto; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); }
.branch-health-row { display: grid; grid-template-columns: var(--gc-size-34) minmax(var(--gc-size-150),1fr) minmax(var(--gc-size-150),auto) repeat(4,minmax(var(--gc-size-56),auto)); align-items: center; gap: var(--gc-size-8); min-height: var(--gc-size-36); padding: 0 var(--gc-size-10); border-bottom: var(--gc-size-1) solid var(--gc-bd2); font-size: var(--gc-size-12); }
.branch-health-row:last-child { border-bottom: 0; }
.branch-health-row:not(.branch-health-head):hover { background: var(--gc-elev); }
.branch-health-head { color: var(--gc-tx3); background: var(--gc-panel); font-size: var(--gc-size-11); }
.branch-health-row > :nth-child(n+4) { text-align: right; font-variant-numeric: tabular-nums; }
.branch-health-row button { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.branch-health-skeleton { display: grid; gap: var(--gc-size-1); overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); }
.branch-health-skeleton-row { display: grid; grid-template-columns: 2fr 1fr repeat(2, var(--gc-size-56)); gap: var(--gc-size-16); align-items: center; min-height: var(--gc-size-36); padding: 0 var(--gc-size-14); background: var(--gc-panel); }
.branch-health-skeleton-row span { height: var(--gc-size-10); border-radius: var(--gc-size-4); background: var(--gc-elev2); }
</style>
