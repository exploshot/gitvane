<script setup lang="ts">
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'
import { openPath, revealItemInDir } from '@tauri-apps/plugin-opener'

import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcFileSearch from '@/components/molecules/GcFileSearch.vue'
import { isDiffFileSummaryArray, useDiffFileStats } from '@/composables/useDiffFileStats'
import { diffFilePath } from '@/composables/useDiffStats'
import { useDiffStatsViewport } from '@/composables/useDiffStatsViewport'
import { fuzzyFileSearch } from '@/composables/useFuzzyFileSearch'
import { FILE_SEARCH_COPY } from '@/constants/fileSearch'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { commands } from '@/types/generated/bindings'
import type { DiffFileStats, DiffFileSummary } from '@/types/generated/bindings'

const props = defineProps<{
  repoPath: string
  activeComparison: WorkingComparison
  entries: DiffFileSummary[]
  stats: Record<string, DiffFileStats>
  selectedPath: string | null
  activeUpdating?: ReadonlySet<string>
  loading: boolean
  query: string
  revision: number
  collectionRevision?: number
  stagingEnabled?: boolean
  mutateFile?: (path: string, verb: 'stage' | 'unstage') => Promise<boolean>
}>()
const emit = defineEmits<{ select: [path: string, comparison: WorkingComparison]; 'update:query': [query: string]; prioritize: [paths: readonly string[]]; mutateFile: [path: string, verb: 'stage' | 'unstage']; ignoreFile: [path: string] }>()
const bulkPending = ref(false)
const bulkProgress = ref<{ verb: 'stage' | 'unstage'; current: number; total: number } | null>(null)
const bulkFailures = ref<Array<{ path: string; message: string }>>([])
const query = computed({ get: () => props.query, set: value => emit('update:query', value) })
const comparisons: WorkingComparison[] = ['workdirToIndex', 'indexToHead']
const expanded = ref<Record<WorkingComparison, boolean>>({ workdirToIndex: true, indexToHead: true })
const unstagedViewport = ref<HTMLElement | null>(null)
const stagedViewport = ref<HTMLElement | null>(null)
const peerComparison = computed<WorkingComparison>(() => props.activeComparison === 'workdirToIndex' ? 'indexToHead' : 'workdirToIndex')
const peerEntries = shallowRef<DiffFileSummary[]>([])
const peerLoading = ref(false)
const peerError = ref<string | null>(null)
const peerCounts = useDiffFileStats()
const peerViewport = computed(() => peerComparison.value === 'workdirToIndex' ? unstagedViewport.value : stagedViewport.value)
const viewport = useDiffStatsViewport(peerViewport, peerCounts.prioritize)
const activeViewport = computed(() => props.activeComparison === 'workdirToIndex' ? unstagedViewport.value : stagedViewport.value)
const activePriority = useDiffStatsViewport(activeViewport, paths => emit('prioritize', paths))
watch(() => [props.entries, props.query], activePriority.refresh, { flush: 'post' })
let generation = 0
let scope: { path: string; comparison: WorkingComparison } | null = null

const groups = computed(() => comparisons.map(comparison => {
  const active = comparison === props.activeComparison
  const entries = active ? props.entries : peerEntries.value
  const filtered = fuzzyFileSearch(entries, props.query, file => [file.oldPath, file.newPath].filter((path): path is string => path !== null))
  return {
    comparison, active, title: comparison === 'workdirToIndex' ? copy.unstaged : copy.staged,
    total: entries.length, stats: active ? props.stats : peerCounts.stats.value,
    updating: active ? props.activeUpdating : peerCounts.updating.value,
    loading: active ? props.loading : peerLoading.value,
    error: active ? null : peerError.value,
    rows: filtered.flatMap(file => { const path = diffFilePath(file); return path === null ? [] : [{ file, path }] }),
  }
}))
const total = computed(() => groups.value.reduce((count, group) => count + group.total, 0))
const matched = computed(() => groups.value.reduce((count, group) => count + group.rows.length, 0))

function setViewport(comparison: WorkingComparison, element: Element | ComponentPublicInstance | null): void {
  const target = comparison === 'workdirToIndex' ? unstagedViewport : stagedViewport
  target.value = element instanceof HTMLElement ? element : null
}
function prioritizePeer(): void {
  const group = groups.value.find(group => !group.active)
  if (group !== undefined && props.query.trim()) peerCounts.prioritize(group.rows.map(row => row.path))
  viewport.refresh()
}

async function mutateAll(comparison: WorkingComparison): Promise<void> {
  if (props.stagingEnabled !== true || bulkPending.value) return
  const group = groups.value.find(item => item.comparison === comparison)
  if (group === undefined || group.rows.length === 0) return
  bulkPending.value = true
  bulkFailures.value = []
  bulkProgress.value = { verb: comparison === 'indexToHead' ? 'unstage' : 'stage', current: 0, total: group.rows.length }
  try {
    for (const [index, row] of group.rows.entries()) {
      bulkProgress.value = { ...bulkProgress.value, current: index + 1 }
      const verb = comparison === 'indexToHead' ? 'unstage' : 'stage'
      const succeeded = props.mutateFile === undefined ? (emit('mutateFile', row.path, verb), true) : await props.mutateFile(row.path, verb)
      if (!succeeded) bulkFailures.value.push({ path: row.path, message: 'The file mutation failed.' })
    }
  } finally {
    bulkPending.value = false
    bulkProgress.value = null
  }
}

function fileActions(comparison: WorkingComparison, path: string) {
  const verb = comparison === 'indexToHead' ? 'unstage' : 'stage'
  const readOnly = props.stagingEnabled === true ? undefined : 'This History view inspector is read-only.'
  return [
    { id: 'inspect', label: 'Open diff' },
    { id: 'copy-path', label: 'Copy file path' },
    { id: verb, label: verb === 'stage' ? 'Stage' : 'Unstage', disabled: props.stagingEnabled !== true, disabledReason: readOnly },
    { id: 'separator-files', label: '', separator: true },
    { id: 'ignore', label: 'Ignore', disabled: props.stagingEnabled !== true, disabledReason: props.stagingEnabled === true ? undefined : 'This History view inspector is read-only.' },
    { id: 'stash', label: 'Stash file', disabled: true, disabledReason: readOnly },
    { id: 'external-diff', label: 'Open in external diff tool', disabled: true, disabledReason: 'External diff-tool selection is not connected yet.' },
    { id: 'external-editor', label: 'Open in external editor', disabled: true, disabledReason: 'External editor selection is not connected yet.' },
    { id: 'default-program', label: 'Open file in default program' },
    { id: 'finder', label: 'Show in Finder' },
    { id: 'separator-patch', label: '', separator: true },
    { id: 'patch', label: 'Create patch from file changes', disabled: true, disabledReason: 'Patch export is not available from this menu yet.' },
    { id: 'edit', label: 'Edit file', disabled: true, disabledReason: readOnly ?? 'Open the file diff to edit it.' },
    { id: 'delete', label: 'Delete file', disabled: true, disabledReason: `Deleting ${path} is not available from this menu yet.`, destructive: true },
  ]
}

async function chooseFileAction(action: string, path: string, comparison: WorkingComparison): Promise<void> {
  if (action === 'inspect') emit('select', path, comparison)
  else if (action === 'copy-path') await navigator.clipboard.writeText(path)
  else if (action === 'stage' && props.stagingEnabled === true) await (props.mutateFile?.(path, 'stage') ?? Promise.resolve(emit('mutateFile', path, 'stage')))
  else if (action === 'unstage' && props.stagingEnabled === true) await (props.mutateFile?.(path, 'unstage') ?? Promise.resolve(emit('mutateFile', path, 'unstage')))
  else if (action === 'ignore' && props.stagingEnabled === true) emit('ignoreFile', path)
  else if (action === 'default-program') await openPath(`${props.repoPath}/${path}`)
  else if (action === 'finder') await revealItemInDir(`${props.repoPath}/${path}`)
}

function activateFileAction(event: KeyboardEvent, action: string, path: string, comparison: WorkingComparison): void {
  if (event.key !== 'Enter' && event.key !== ' ') return
  event.preventDefault()
  void chooseFileAction(action, path, comparison)
}

function onFileShortcut(event: KeyboardEvent, path: string, comparison: WorkingComparison): void {
  if (event.key !== '+' && event.key !== '=' && event.key !== 'Add' && event.key !== '-' && event.key !== 'Subtract') return
  if (props.stagingEnabled !== true || bulkPending.value) return
  event.preventDefault()
  void chooseFileAction(event.key === '-' || event.key === 'Subtract' ? 'unstage' : 'stage', path, comparison)
}

function onSelectedFileShortcut(event: KeyboardEvent): void {
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return
  if (event.key !== '+' && event.key !== '=' && event.key !== 'Add' && event.key !== '-' && event.key !== 'Subtract') return
  if (props.stagingEnabled !== true || bulkPending.value || props.selectedPath === null) return
  const group = groups.value.find(item => item.active && item.rows.some(row => row.path === props.selectedPath))
  if (group === undefined) return
  event.preventDefault()
  void chooseFileAction(event.key === '-' || event.key === 'Subtract' ? 'unstage' : 'stage', props.selectedPath, group.comparison)
}
async function loadPeer(): Promise<void> {
  const request = ++generation
  const path = props.repoPath
  const comparison = peerComparison.value
  const revision = props.revision
  const collectionRevision = props.collectionRevision
  const sameScope = scope?.path === path && scope.comparison === comparison
  if (sameScope) peerCounts.invalidate()
  else { peerCounts.stop(); peerEntries.value = [] }
  scope = { path, comparison }
  peerLoading.value = true
  peerError.value = null
  const current = () => generation === request && props.repoPath === path
    && peerComparison.value === comparison && props.revision === revision
    && props.collectionRevision === collectionRevision
  try {
    const result = await commands.listDiffFiles(path, { kind: comparison })
    if (!current()) return
    if (result.status === 'error') { peerError.value = result.error.message; return }
    if (!isDiffFileSummaryArray(result.data)) { peerError.value = copy.invalidDiff; return }
    peerEntries.value = result.data
    peerCounts.start(path, { kind: comparison }, result.data, current, sameScope)
    if (!expanded.value[comparison]) peerCounts.pause()
    prioritizePeer()
  } catch (reason: unknown) {
    if (current()) peerError.value = reason instanceof Error ? reason.message : copy.diffFailed
  } finally {
    if (current()) peerLoading.value = false
  }
}
watch(() => [props.repoPath, props.activeComparison, props.revision, props.collectionRevision] as const, () => { void loadPeer() }, { immediate: true, flush: 'sync' })
watch(() => expanded.value[peerComparison.value], open => {
  if (open) { peerCounts.resume(); prioritizePeer() } else peerCounts.pause()
})
watch([groups, query], prioritizePeer, { flush: 'post' })
onScopeDispose(() => { generation += 1 })
</script>

<template>
  <div class="working-changes-lists" data-working-changes-lists @keydown="onSelectedFileShortcut">
    <GcFileSearch v-model="query" :matched="matched" :total="total" />
    <p v-if="bulkProgress" role="status" class="changes-bulk-progress">
      {{ bulkProgress.verb === 'stage' ? 'Staging' : 'Unstaging' }} {{ bulkProgress.current }} of {{ bulkProgress.total }}…
    </p>
    <div v-if="bulkFailures.length > 0" role="alert" class="changes-bulk-failures">
      <p>{{ bulkFailures.length }} file{{ bulkFailures.length === 1 ? '' : 's' }} failed.</p>
      <p v-for="failure in bulkFailures" :key="failure.path">{{ failure.path }}: {{ failure.message }}</p>
    </div>
    <section v-for="group in groups" :key="group.comparison" class="changes-group" :class="{ collapsed: !expanded[group.comparison] }" :data-comparison="group.comparison">
      <div class="changes-heading" role="button" tabindex="0" :aria-expanded="expanded[group.comparison]" :aria-busy="group.loading" @click="expanded[group.comparison] = !expanded[group.comparison]" @keydown.enter.prevent="expanded[group.comparison] = !expanded[group.comparison]" @keydown.space.prevent="expanded[group.comparison] = !expanded[group.comparison]">
        <span aria-hidden="true">{{ expanded[group.comparison] ? '▾' : '▸' }}</span>
        <span>{{ group.title }}</span>
        <span class="changes-count">{{ group.total }}</span>
        <span v-if="group.loading" class="changes-loading">{{ copy.loading }}</span>
        <button v-if="stagingEnabled && group.comparison === 'workdirToIndex'" type="button" class="changes-bulk-action changes-bulk-action-stage" :disabled="bulkPending || group.rows.length === 0" data-stage-all @click.stop="mutateAll(group.comparison)">Stage All Changes</button>
        <button v-if="stagingEnabled && group.comparison === 'indexToHead'" type="button" class="changes-bulk-action changes-bulk-action-unstage" :disabled="bulkPending || group.rows.length === 0" data-unstage-all @click.stop="mutateAll(group.comparison)">Unstage All Changes</button>
      </div>
      <div v-show="expanded[group.comparison]" :ref="element => setViewport(group.comparison, element)" class="changes-files">
        <GcContextMenu v-for="row in group.rows" :key="row.path" :actions="fileActions(group.comparison, row.path)" @select="chooseFileAction($event, row.path, group.comparison)">
          <div class="changes-file-action-row" @keydown="onFileShortcut($event, row.path, group.comparison)">
            <GcCommitFileRow :file="row.file" :path="row.path" :stats="group.stats[row.path]" :updating="group.updating?.has(row.path) ?? false" :selected="group.active && row.path === selectedPath" @select="path => emit('select', path, group.comparison)" />
            <button
              type="button"
              class="changes-file-action"
              :class="group.comparison === 'workdirToIndex' ? 'changes-file-action-stage' : 'changes-file-action-unstage'"
              :disabled="stagingEnabled !== true || bulkPending || group.updating?.has(row.path) === true"
              :aria-label="group.comparison === 'workdirToIndex' ? `Stage ${row.path}` : `Unstage ${row.path}`"
              :title="stagingEnabled === true ? undefined : 'This History view inspector is read-only.'"
              :data-staging-verb="group.comparison === 'workdirToIndex' ? 'stage' : 'unstage'"
              @click="chooseFileAction(group.comparison === 'workdirToIndex' ? 'stage' : 'unstage', row.path, group.comparison)"
              @keydown="activateFileAction($event, group.comparison === 'workdirToIndex' ? 'stage' : 'unstage', row.path, group.comparison)"
            >{{ group.comparison === 'workdirToIndex' ? '+' : '−' }}</button>
          </div>
        </GcContextMenu>
        <p v-if="!group.loading && group.rows.length === 0 && group.error === null" class="changes-message">{{ query.trim() ? FILE_SEARCH_COPY.empty : copy.empty }}</p>
      </div>
      <div v-if="group.error" class="changes-error" role="alert">
        <span>{{ group.error }}</span>
        <button type="button" @click="loadPeer">{{ copy.retry }}</button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.working-changes-lists { display: flex; flex-direction: column; flex: 1; min-height: 0; overflow: hidden; }
.changes-bulk-progress { flex: none; padding: var(--gc-size-5) var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); color: var(--gc-tx2); font-size: var(--gc-size-11); }
.changes-bulk-failures { flex: none; padding: var(--gc-size-5) var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); color: var(--gc-red); font-size: var(--gc-size-11); }
.changes-group { display: flex; flex-direction: column; flex: 1; min-height: 0; overflow: hidden; }
.changes-group.collapsed { flex: none; }
.changes-heading { display: flex; align-items: center; flex: none; gap: var(--gc-size-6); height: var(--gc-size-32); padding: 0 var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); color: var(--gc-tx2); font-size: var(--gc-size-12); text-align: left; }
.changes-bulk-action { margin-left: auto; padding: var(--gc-size-4) var(--gc-size-7); border: var(--gc-size-1) solid currentColor; border-radius: var(--gc-size-4); font-size: var(--gc-size-10_5); font-weight: 600; white-space: nowrap; }
.changes-bulk-action-stage { color: var(--gc-green); }
.changes-bulk-action-unstage { color: var(--gc-red); }
.changes-bulk-action:disabled { cursor: not-allowed; opacity: .45; }
.changes-count { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.changes-loading { margin-left: auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.changes-files { flex: 1; min-height: 0; overflow: auto; }
.changes-file-action-row { display: flex; min-width: 0; align-items: center; }
.changes-file-action-row :deep([data-commit-file-row]) { min-width: 0; flex: 1; }
.changes-file-action { width: 0; height: var(--gc-size-28); flex: none; margin-right: 0; overflow: hidden; border: 0 solid currentColor; border-radius: var(--gc-size-4); background: var(--gc-panel); font-size: var(--gc-size-15); font-weight: 700; line-height: 1; opacity: 0; pointer-events: none; transition: width 140ms ease, margin-right 140ms ease, opacity 100ms ease, border-width 140ms ease; }
.changes-file-action-row:hover .changes-file-action, .changes-file-action-row:has(.changes-file-action:focus-visible) .changes-file-action { width: var(--gc-size-28); margin-right: var(--gc-size-4); border-width: var(--gc-size-1); opacity: 1; pointer-events: auto; }
.changes-file-action-stage { color: var(--gc-green); }
.changes-file-action-unstage { color: var(--gc-red); }
.changes-file-action:hover:not(:disabled) { background: var(--gc-elev); }
.changes-file-action:disabled { cursor: not-allowed; opacity: .45; }
.changes-message, .changes-error { padding: var(--gc-size-8); font-size: var(--gc-size-12); color: var(--gc-tx3); }
.changes-error { display: flex; flex: none; gap: var(--gc-size-8); color: var(--gc-red); }
.changes-error button { margin-left: auto; color: var(--gc-ac); }
</style>
