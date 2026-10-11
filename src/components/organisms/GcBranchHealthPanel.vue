<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import { BRANCH_HEALTH_COPY as copy, BRANCH_HEALTH_LOCAL_REF_PREFIX, DEFAULT_STALE_AFTER_DAYS, MAX_STALE_AFTER_DAYS, MIN_STALE_AFTER_DAYS } from '@/constants/branchHealth'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { commands } from '@/types/generated/bindings'
import type { BranchHygieneEntry, BranchHygieneReport } from '@/types/generated/bindings'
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
    for (const row of result.data.health.rows) {
      const reason = row.reason === 'unknown' || row.reason === 'stale' || row.reason === 'diverged'
        ? copy.reason[row.reason] : row.stale ? copy.reason.stale : null
      const protectedReason = row.protected
        ? result.data.entries.find(entry => entry.branchName === row.branchName)?.worktrees.length
          ? copy.worktreeProtected : copy.protected : null
      if (reason !== null || protectedReason !== null) {
        backgroundTasks.warn({ kind: 'component-progress', repoPath: path, subject: copy.heading,
          identityKey: row.branchName }, [reason, protectedReason].filter(Boolean).join(' · '))
      }
    }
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
      <label class="flex items-center gap-gc-6">{{ copy.base }}
        <select v-model="selectedBase" :aria-label="copy.base" :disabled="deleting" class="gc-settings-input">
          <option v-for="branch in localBranches" :key="branch.fullName" :value="branch.fullName">{{ branch.name }}</option>
        </select>
      </label>
      <label class="flex items-center gap-gc-6">{{ copy.staleAfter }}
        <input v-model.number="staleAfterDays" type="number" :min="MIN_STALE_AFTER_DAYS" :max="MAX_STALE_AFTER_DAYS" :aria-label="copy.staleAfter" :disabled="deleting" class="gc-settings-input w-gc-74">
      </label>
      <button type="button" class="gc-settings-button" :disabled="deleting" @click="load">{{ copy.retry }}</button>
    </header>
    <p v-if="state === 'loading'" role="status">{{ copy.loading }}</p>
    <div v-else-if="state === 'unavailable'" />
    <p v-else-if="state === 'ready' && rows.length === 0" role="status">{{ copy.empty }}</p>
    <template v-else-if="state === 'ready'">
      <h3 class="text-gc-14 font-semibold">{{ copy.cleanup }}</h3>
      <div class="grid grid-cols-[auto_minmax(0,1fr)_repeat(4,auto)] gap-gc-8 text-gc-12">
        <span /> <span /> <span>{{ copy.age }}</span> <span>{{ copy.ahead }}</span> <span>{{ copy.behind }}</span> <span>{{ copy.debt }}</span>
        <template v-for="row in rows" :key="row.branchName">
          <input type="checkbox" :aria-label="copy.select(row.branchName)" :checked="selected.has(row.branchName)"
            :disabled="deleting || !removable(row.branchName)" @change="toggle(row.branchName)">
          <div class="min-w-0">
            <button type="button" class="text-ac hover:underline" :aria-label="copy.openGraph(row.branchName)"
              :disabled="row.tipOid === null" @click="openGraph(row.tipOid)">{{ row.branchName }}</button>
          </div>
          <span>{{ row.ageDays === null ? copy.unknown : copy.days(row.ageDays) }}</span>
          <span>{{ row.ahead ?? copy.unknown }}</span>
          <span>{{ row.behind ?? copy.unknown }}</span>
          <span>{{ row.debt ?? copy.unknown }}</span>
        </template>
      </div>
      <div class="flex items-center gap-gc-8">
        <button type="button" class="gc-settings-button" data-ui="branch-health.delete-selected" :disabled="deleting || selectedEntries.length === 0" @click="confirming = true">{{ copy.deleteSelected }}</button>
        <template v-if="confirming">
          <span role="status">{{ copy.confirm(selectedEntries.length) }}</span>
          <button type="button" class="gc-settings-button text-red" data-ui="branch-health.confirm-delete" @click="deleteSelected">{{ copy.confirmDelete }}</button>
          <button type="button" class="gc-settings-button" @click="confirming = false">{{ copy.cancel }}</button>
        </template>
      </div>
    </template>
  </section>
</template>
