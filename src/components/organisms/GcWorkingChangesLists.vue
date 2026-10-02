<script setup lang="ts">
import { computed, onScopeDispose, ref, shallowRef, useId, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcFileSearch from '@/components/molecules/GcFileSearch.vue'
import { isDiffFileSummaryArray, useDiffFileStats } from '@/composables/useDiffFileStats'
import type { PathDiffFileStats } from '@/composables/useDiffFileStats'
import { diffFilePath } from '@/composables/useDiffStats'
import { useDiffStatsViewport } from '@/composables/useDiffStatsViewport'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { fuzzyFileSearch } from '@/composables/useFuzzyFileSearch'
import { useWorkdirFileOpener } from '@/composables/useWorkdirFileOpener'
import { CONTEXT_MENU_COPY, conditionalItem, disabledItem, menuItem, menuSeparator } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { FILE_SEARCH_COPY } from '@/constants/fileSearch'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { matchesKeyboardShortcut, STAGE_SELECTED_FILE_SHORTCUT, UNSTAGE_SELECTED_FILE_SHORTCUT } from '@/constants/keyboardShortcuts'
import { STAGING_COPY, WORKING_CHANGES_OVERSCAN_ROWS } from '@/constants/staging'
import type { FileStagingBatch, StagingVerb } from '@/constants/staging'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { WorkingComparison, WorkingListScope } from '@/constants/repositoryWorkbench'
import { diffTargetKey } from '@/composables/useDiffTarget'
import type { DiffFileSummary, DiffTarget } from '@/types/generated/bindings'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useRepositoryStore } from '@/stores/repository'

const props = defineProps<{
  repoPath: string
  activeComparison: WorkingComparison
  entries: DiffFileSummary[]
  stats: Record<string, PathDiffFileStats>
  selectedPath: string | null
  activeUpdating?: ReadonlySet<string>
  loadedFor: WorkingListScope | null
  target: DiffTarget
  query: string
  revision: number
  collectionRevision?: number
  stagingEnabled?: boolean
  mutateFile?: (path: string, verb: 'stage' | 'unstage') => Promise<boolean>
  mutateFiles?: (paths: readonly string[], verb: StagingVerb) => Promise<void>
  stagingBatch?: FileStagingBatch
}>()
const historyPurge = useHistoryPurgeStore()
const repository = useRepositoryStore()
const emit = defineEmits<{ select: [path: string, comparison: WorkingComparison]; 'update:query': [query: string]; prioritize: [paths: readonly string[]]; mutateFile: [path: string, verb: 'stage' | 'unstage']; ignoreFile: [path: string] }>()
const bulkPending = computed(() => props.stagingBatch?.pending === true)
const bulkProgress = computed(() => props.stagingBatch?.progress ?? null)
const bulkFailures = computed(() => props.stagingBatch?.failures ?? [])
const query = computed({ get: () => props.query, set: value => emit('update:query', value) })
const comparisons: WorkingComparison[] = ['workdirToIndex', 'indexToHead']
const groupId = `working-changes-${useId()}`
const expanded = ref<Record<WorkingComparison, boolean>>({ workdirToIndex: true, indexToHead: true })
const unstagedViewport = ref<HTMLElement | null>(null)
const stagedViewport = ref<HTMLElement | null>(null)
const peerComparison = computed<WorkingComparison>(() => props.activeComparison === 'workdirToIndex' ? 'indexToHead' : 'workdirToIndex')
const peerEntries = shallowRef<DiffFileSummary[]>([])
const peerLoading = ref(false)
const peerSettled = ref(false)
const peerError = ref<string | null>(null)
const activeSettled = computed(() => props.loadedFor?.repoPath === props.repoPath && props.loadedFor.target === diffTargetKey(props.target))
const { error: workdirFileError, open: openWorkdirFile, reveal: revealWorkdirFile } = useWorkdirFileOpener()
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
    empty: comparison === 'workdirToIndex' ? copy.unstagedEmpty : copy.stagedEmpty,
    total: entries.length, stats: active ? props.stats : peerCounts.stats.value,
    updating: active ? props.activeUpdating : peerCounts.updating.value,
    loading: active ? !activeSettled.value : peerLoading.value && !peerSettled.value,
    error: active ? null : peerError.value,
    rows: filtered.flatMap(file => { const path = diffFilePath(file); return path === null ? [] : [{ file, path }] }),
  }
}))
const total = computed(() => groups.value.reduce((count, group) => count + group.total, 0))
const matched = computed(() => groups.value.reduce((count, group) => count + group.rows.length, 0))
const virtualRows = {
  workdirToIndex: useFixedRowVirtualizer(
    computed(() => groups.value.flatMap(group => group.comparison === 'workdirToIndex' ? group.rows : [])),
    COMMIT_ROW_HEIGHT_PX, WORKING_CHANGES_OVERSCAN_ROWS,
  ),
  indexToHead: useFixedRowVirtualizer(
    computed(() => groups.value.flatMap(group => group.comparison === 'indexToHead' ? group.rows : [])),
    COMMIT_ROW_HEIGHT_PX, WORKING_CHANGES_OVERSCAN_ROWS,
  ),
}

function setViewport(comparison: WorkingComparison, element: Element | ComponentPublicInstance | null): void {
  const target = comparison === 'workdirToIndex' ? unstagedViewport : stagedViewport
  target.value = element instanceof HTMLElement ? element : null
  virtualRows[comparison].containerRef.value = target.value
}
function prioritizePeer(): void {
  const group = groups.value.find(group => !group.active)
  if (group !== undefined && props.query.trim()) peerCounts.prioritize(group.rows.map(row => row.path))
  viewport.refresh()
}

async function mutateAll(comparison: WorkingComparison): Promise<void> {
  if (props.stagingEnabled !== true || bulkPending.value || props.mutateFiles === undefined) return
  const group = groups.value.find(item => item.comparison === comparison)
  if (group === undefined || group.rows.length === 0) return
  await props.mutateFiles(group.rows.map(row => row.path), comparison === 'indexToHead' ? 'unstage' : 'stage')
}

const { labels, unavailable } = CONTEXT_MENU_COPY

function fileActions(comparison: WorkingComparison, path: string): ContextMenuAction[] {
  const staging = props.stagingEnabled === true
  const verb = comparison === 'indexToHead' ? 'unstage' : 'stage'
  return [
    menuItem('inspect', labels.openDiff),
    menuItem('copy-path', labels.copyFilePath),
    menuItem('purge-history', HISTORY_PURGE_COPY.action, true),
    conditionalItem(staging, verb, verb === 'stage' ? STAGING_COPY.stage : STAGING_COPY.unstage, unavailable.historyReadOnly),
    menuSeparator('separator-files'),
    conditionalItem(staging, 'ignore', labels.ignoreFile, unavailable.historyReadOnly),
    disabledItem('stash', labels.stashFile, staging ? unavailable.fileStash : unavailable.historyReadOnly),
    disabledItem('external-diff', labels.openInExternalDiff, unavailable.externalDiff),
    disabledItem('external-editor', labels.openInExternalEditor, unavailable.externalEditor),
    menuItem('default-program', labels.openInDefaultProgram),
    menuItem('finder', labels.showInFinder),
    menuSeparator('separator-patch'),
    disabledItem('patch', labels.createPatchFromFile, unavailable.patchExport),
    disabledItem('edit', labels.editFile, staging ? unavailable.editViaDiff : unavailable.historyReadOnly),
    disabledItem('delete', labels.deleteFile, unavailable.deleteFile(path), true),
  ]
}

async function chooseFileAction(action: string, path: string, comparison: WorkingComparison): Promise<void> {
  if (action === 'inspect') emit('select', path, comparison)
  else if (action === 'copy-path') await navigator.clipboard.writeText(path)
  else if (action === 'purge-history') historyPurge.open(props.repoPath, [path])
  else if (action === 'stage' && props.stagingEnabled === true) await (props.mutateFile?.(path, 'stage') ?? Promise.resolve(emit('mutateFile', path, 'stage')))
  else if (action === 'unstage' && props.stagingEnabled === true) await (props.mutateFile?.(path, 'unstage') ?? Promise.resolve(emit('mutateFile', path, 'unstage')))
  else if (action === 'ignore' && props.stagingEnabled === true) emit('ignoreFile', path)
  else if (action === 'default-program') await openWorkdirFile(props.repoPath, path)
  else if (action === 'finder') await revealWorkdirFile(props.repoPath, path)
}

function onFileShortcut(event: KeyboardEvent, path: string, comparison: WorkingComparison): void {
  if (event.defaultPrevented) return
  const unstage = matchesKeyboardShortcut(event, UNSTAGE_SELECTED_FILE_SHORTCUT)
  if (!unstage && !matchesKeyboardShortcut(event, STAGE_SELECTED_FILE_SHORTCUT)) return
  event.preventDefault()
  if (props.stagingEnabled !== true || bulkPending.value) return
  void chooseFileAction(unstage ? 'unstage' : 'stage', path, comparison)
}

function onSelectedFileShortcut(event: KeyboardEvent): void {
  if (event.defaultPrevented) return
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return
  const unstage = matchesKeyboardShortcut(event, UNSTAGE_SELECTED_FILE_SHORTCUT)
  if (!unstage && !matchesKeyboardShortcut(event, STAGE_SELECTED_FILE_SHORTCUT)) return
  if (props.stagingEnabled !== true || bulkPending.value || props.selectedPath === null) return
  const group = groups.value.find(item => item.active && item.rows.some(row => row.path === props.selectedPath))
  if (group === undefined) return
  event.preventDefault()
  void chooseFileAction(unstage ? 'unstage' : 'stage', props.selectedPath, group.comparison)
}
async function loadPeer(): Promise<void> {
  const request = ++generation
  const path = props.repoPath
  const comparison = peerComparison.value
  const revision = props.revision
  const collectionRevision = props.collectionRevision
  const sameScope = scope?.path === path && scope.comparison === comparison
  if (sameScope) peerCounts.invalidate()
  else { peerCounts.stop(); peerEntries.value = []; peerSettled.value = false }
  scope = { path, comparison }
  peerLoading.value = true
  peerError.value = null
  const current = () => generation === request && props.repoPath === path
    && peerComparison.value === comparison && props.revision === revision
    && props.collectionRevision === collectionRevision
  try {
    const result = await repository.listDiffFiles(path, { kind: comparison })
    if (!current()) return
    if (result.status === 'error') { peerError.value = result.error.message; return }
    if (!isDiffFileSummaryArray(result.data)) { peerError.value = copy.invalidDiff; return }
    peerEntries.value = result.data
    peerCounts.start(path, { kind: comparison }, result.data, current, sameScope)
    if (!expanded.value[comparison]) peerCounts.pause()
    prioritizePeer()
  } catch (reason: unknown) {
    if (current()) peerError.value = errorMessage(reason, copy.diffFailed)
  } finally {
    if (current()) { peerLoading.value = false; peerSettled.value = true }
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
      {{ STAGING_COPY.progress(bulkProgress.verb === 'stage' ? STAGING_COPY.staging : STAGING_COPY.unstaging, bulkProgress.current, bulkProgress.total) }}
    </p>
    <div v-if="bulkFailures.length > 0" role="alert" class="changes-bulk-failures">
      <p>{{ STAGING_COPY.failureCount(bulkFailures.length) }}</p>
      <p v-for="failure in bulkFailures" :key="failure.path">{{ STAGING_COPY.failureDetail(failure.path, failure.message) }}</p>
    </div>
    <p v-if="workdirFileError" role="alert" class="changes-error">{{ workdirFileError.code }}: {{ workdirFileError.message }}</p>
    <section v-for="group in groups" :key="group.comparison" class="changes-group" :class="{ collapsed: !expanded[group.comparison] }" :data-comparison="group.comparison">
      <div class="changes-heading">
        <button type="button" class="changes-disclosure" :aria-expanded="expanded[group.comparison]" :aria-controls="`${groupId}-${group.comparison}`" :aria-busy="group.loading" @click="expanded[group.comparison] = !expanded[group.comparison]">
          <GcIcon :name="expanded[group.comparison] ? 'chevronDown' : 'chevronRight'" aria-hidden="true" size="utility" />
          <span>{{ group.title }}</span>
          <span class="changes-count">{{ group.total }}</span>
          <span v-if="group.loading" class="changes-loading">{{ copy.loading }}</span>
        </button>
        <button v-if="stagingEnabled && group.comparison === 'workdirToIndex'" type="button" class="changes-bulk-action changes-bulk-action-stage" :disabled="mutateFiles === undefined || bulkPending || group.rows.length === 0" data-stage-all @click.stop="mutateAll(group.comparison)">{{ query.trim() ? STAGING_COPY.stageFiltered : STAGING_COPY.stageAll }}</button>
        <button v-if="stagingEnabled && group.comparison === 'indexToHead'" type="button" class="changes-bulk-action changes-bulk-action-unstage" :disabled="mutateFiles === undefined || bulkPending || group.rows.length === 0" data-unstage-all @click.stop="mutateAll(group.comparison)">{{ query.trim() ? STAGING_COPY.unstageFiltered : STAGING_COPY.unstageAll }}</button>
      </div>
      <div v-show="expanded[group.comparison]" :id="`${groupId}-${group.comparison}`" :ref="element => setViewport(group.comparison, element)" class="changes-files" data-diff-stats-list @scroll="virtualRows[group.comparison].onScroll">
        <div class="changes-virtual-space" :style="{ height: `${virtualRows[group.comparison].totalHeightPx.value}px` }">
          <GcContextMenu v-for="(row, index) in virtualRows[group.comparison].visibleItems.value" :key="row.path" :actions="fileActions(group.comparison, row.path)" class="changes-virtual-row" :style="{ top: `${(virtualRows[group.comparison].range.value.first + index) * COMMIT_ROW_HEIGHT_PX}px`, height: `${COMMIT_ROW_HEIGHT_PX}px` }" @select="chooseFileAction($event, row.path, group.comparison)">
            <div class="changes-file-action-row" @keydown="onFileShortcut($event, row.path, group.comparison)">
              <GcCommitFileRow :file="row.file" :path="row.path" :stats="group.stats[row.path]" :updating="group.updating?.has(row.path) ?? false" :selected="group.active && row.path === selectedPath" @select="path => emit('select', path, group.comparison)" />
              <button
                type="button"
                class="changes-file-action"
                :class="group.comparison === 'workdirToIndex' ? 'changes-file-action-stage' : 'changes-file-action-unstage'"
                :disabled="stagingEnabled !== true || bulkPending || group.updating?.has(row.path) === true"
                :aria-label="group.comparison === 'workdirToIndex' ? STAGING_COPY.stageFile(row.path) : STAGING_COPY.unstageFile(row.path)"
                :title="stagingEnabled === true ? undefined : CONTEXT_MENU_COPY.unavailable.historyReadOnly"
                :data-staging-verb="group.comparison === 'workdirToIndex' ? 'stage' : 'unstage'"
                @click="chooseFileAction(group.comparison === 'workdirToIndex' ? 'stage' : 'unstage', row.path, group.comparison)"
              >{{ group.comparison === 'workdirToIndex' ? STAGING_COPY.stageGlyph : STAGING_COPY.unstageGlyph }}</button>
            </div>
          </GcContextMenu>
        </div>
        <p v-if="!group.loading && group.rows.length === 0 && group.error === null" class="changes-message" data-changes-empty>{{ query.trim() ? FILE_SEARCH_COPY.empty : group.empty }}</p>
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
.changes-disclosure { display: flex; min-width: 0; flex: 1; align-self: stretch; align-items: center; gap: var(--gc-size-6); text-align: left; }
.changes-disclosure:focus-visible, .changes-bulk-action:focus-visible, .changes-file-action:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.changes-bulk-action { margin-left: auto; padding: var(--gc-size-4) var(--gc-size-7); border: var(--gc-size-1) solid currentColor; border-radius: var(--gc-size-4); font-size: var(--gc-size-10_5); font-weight: 600; white-space: nowrap; }
.changes-bulk-action-stage { color: var(--gc-green); }
.changes-bulk-action-unstage { color: var(--gc-red); }
.changes-bulk-action:disabled { cursor: not-allowed; border-color: var(--gc-bd); color: var(--gc-tx3); }
.changes-count { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.changes-loading { margin-left: auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.changes-files { flex: 1; min-height: 0; overflow: auto; }
.changes-virtual-space { position: relative; }
.changes-virtual-row { position: absolute; inset-inline: 0; }
.changes-file-action-row { display: flex; min-width: 0; align-items: center; }
.changes-file-action-row :deep([data-commit-file-row]) { min-width: 0; flex: 1; }
.changes-file-action { width: 0; height: var(--gc-size-28); flex: none; margin-right: 0; overflow: hidden; border: 0 solid currentColor; border-radius: var(--gc-size-4); background: var(--gc-panel); font-size: var(--gc-size-15); font-weight: 700; line-height: 1; opacity: 0; pointer-events: none; transition: width 140ms ease, margin-right 140ms ease, opacity 100ms ease, border-width 140ms ease; }
.changes-file-action-row:hover .changes-file-action, .changes-file-action-row:focus-within .changes-file-action { width: var(--gc-size-28); margin-right: var(--gc-size-4); border-width: var(--gc-size-1); opacity: 1; pointer-events: auto; }
.changes-file-action-stage { color: var(--gc-green); }
.changes-file-action-unstage { color: var(--gc-red); }
.changes-file-action:hover:not(:disabled) { background: var(--gc-elev); }
.changes-file-action:disabled { cursor: not-allowed; opacity: .45; }
.changes-message, .changes-error { padding: var(--gc-size-8); font-size: var(--gc-size-12); color: var(--gc-tx3); }
.changes-error { display: flex; flex: none; gap: var(--gc-size-8); color: var(--gc-red); }
.changes-error button { margin-left: auto; color: var(--gc-ac); }
@media (hover: none) {
  .changes-file-action { width: var(--gc-size-28); margin-right: var(--gc-size-4); border-width: var(--gc-size-1); opacity: 1; pointer-events: auto; }
}
@media (prefers-reduced-motion: reduce) {
  .changes-file-action { transition: none; }
}
</style>
