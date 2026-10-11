<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcFileSearch from '@/components/molecules/GcFileSearch.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import { CONTEXT_MENU_COPY, disabledItem, menuItem, menuSeparator } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { useFuzzyFileSearch } from '@/composables/useFuzzyFileSearch'
import { FILE_SEARCH_COPY } from '@/constants/fileSearch'
import { matchesKeyboardShortcut, STAGE_SELECTED_FILE_SHORTCUT, UNSTAGE_SELECTED_FILE_SHORTCUT } from '@/constants/keyboardShortcuts'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcWorkingTreeHeader from '@/components/molecules/GcWorkingTreeHeader.vue'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'
import { useWorkdirFileOpener } from '@/composables/useWorkdirFileOpener'
import { useWorkingTreeRows } from '@/composables/useWorkingTreeRows'
import { REPOSITORY_COPY } from '@/constants/copy'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useOwnershipGaps } from '@/composables/useOwnershipGaps'
import GcOwnershipGaps from '@/components/molecules/GcOwnershipGaps.vue'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'

const props = withDefaults(defineProps<{ selectedKey?: string | null; query?: string }>(), { selectedKey: null })

const emit = defineEmits<{ select: [path: string, group: RepositoryStatusGroup]; 'update:query': [query: string] }>()

const store = useRepositoryStore()
const messages = useMessagesStore()
const historyPurge = useHistoryPurgeStore()
const { loadState, ipcContractState, repoPath, status, stagingPending, stagingError, stagingBatch } = storeToRefs(store)
const ownership = useOwnershipGaps(() => repoPath.value)
const { valid, rows, clean } = useWorkingTreeRows()
const { query: fileQuery, filtered } = useFuzzyFileSearch(rows, row => [row.entry.path, row.entry.origPath].filter((path): path is string => typeof path === 'string'))
watch(() => props.query, value => { if (value !== undefined) fileQuery.value = value }, { immediate: true })
watch(fileQuery, value => emit('update:query', value))
watch(() => [store.activeTabId, store.repoPath], (current, previous) => {
  if (previous && current.every((value, index) => value === previous[index])) return
  fileQuery.value = '' })
const listRef = ref<HTMLElement | null>(null)
const scrollbarWidth = useScrollbarWidth(listRef)
const knownClean = computed(() => loadState.value === 'ready' && valid.value && clean.value && stagingError.value === null && !stagingBatch.value.pending)
const bulkPending = computed(() => stagingBatch.value.pending)
const bulkFailures = computed(() => stagingBatch.value.failures)
const { error: workdirFileError, open: openWorkdirFile, reveal: revealWorkdirFile } = useWorkdirFileOpener()
let seenBulkFailures = new Set<string>()
watch(() => JSON.stringify(bulkFailures.value), () => {
  const current = new Set<string>()
  for (const failure of bulkFailures.value) {
    const key = `${repoPath.value}:${failure.path}:${failure.message}`
    current.add(key)
    if (!seenBulkFailures.has(key)) messages.add({ key, severity: 'error', source: REPOSITORY_STATUS_COPY.heading,
      text: STAGING_COPY.failureDetail(failure.path, failure.message) })
  }
  seenBulkFailures = current
}, { immediate: true })
watch(() => workdirFileError.value?.message, failure => {
  if (failure) messages.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: REPOSITORY_STATUS_COPY.heading, text: failure,
    detail: workdirFileError.value?.code })
})
watch(() => [store.error, stagingError.value] as const, failures => {
  const seen = new Set<string>()
  for (const failure of failures) {
    if (failure !== null && !seen.has(failure.message) && !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(failure.code)) {
      seen.add(failure.message)
      messages.add({ key: `status-panel:${repoPath.value}:${failure.message}`, severity: 'error', source: REPOSITORY_STATUS_COPY.heading, text: failure.message })
    }
  }
})

const stageableRows = () => filtered.value.filter(row => row.group !== 'staged')
const unstageableRows = () => filtered.value.filter(row => row.group === 'staged')
const rowsForGroup = (group: RepositoryStatusGroup) => filtered.value.filter(row => row.group === group)

async function mutateAll(kind: 'stage' | 'unstage'): Promise<void> {
  if (bulkPending.value) return
  const targets = (kind === 'stage' ? stageableRows() : unstageableRows()).map(row => row.entry.path)
  await store.mutateFiles(targets, kind)
}

const { labels, unavailable } = CONTEXT_MENU_COPY

function fileActions(group: RepositoryStatusGroup, path: string): ContextMenuAction[] {
  const verb = group === 'staged' ? 'unstage' : 'stage'
  return [
    menuItem(verb, group === 'staged' ? STAGING_COPY.unstage : STAGING_COPY.stage),
    menuItem('inspect', labels.openDiff),
    menuItem('copy-path', labels.copyFilePath),
    menuItem('purge-history', HISTORY_PURGE_COPY.action, true),
    menuSeparator('separator-files'),
    menuItem('ignore', labels.ignoreFile),
    disabledItem('stash', labels.stashFile, unavailable.fileStash),
    disabledItem('external-diff', labels.openInExternalDiff, unavailable.externalDiff),
    disabledItem('external-editor', labels.openInExternalEditor, unavailable.externalEditor),
    menuItem('default-program', labels.openInDefaultProgram),
    menuItem('finder', labels.showInFinder),
    menuSeparator('separator-patch'),
    disabledItem('patch', labels.createPatchFromFile, unavailable.patchExport),
    disabledItem('edit', labels.editFile, unavailable.editViaDiff),
    disabledItem('delete', labels.deleteFile, unavailable.deleteFile(path), true),
  ]
}

async function chooseFileAction(action: string, path: string, group: RepositoryStatusGroup): Promise<void> {
  if (action === 'stage' || action === 'unstage') await store.mutateFile(path, action)
  else if (action === 'inspect') emit('select', path, group)
  else if (action === 'copy-path') await navigator.clipboard.writeText(path)
  else if (action === 'purge-history' && repoPath.value !== null) historyPurge.open(repoPath.value, [path])
  else if (action === 'ignore') await store.ignoreFile(path)
  else if (action === 'default-program' && repoPath.value !== null) await openWorkdirFile(repoPath.value, path)
  else if (action === 'finder' && repoPath.value !== null) await revealWorkdirFile(repoPath.value, path)
}

function onFileShortcut(event: KeyboardEvent, path: string, group: RepositoryStatusGroup): void {
  if (event.defaultPrevented) return
  const unstage = matchesKeyboardShortcut(event, UNSTAGE_SELECTED_FILE_SHORTCUT)
  const stage = matchesKeyboardShortcut(event, STAGE_SELECTED_FILE_SHORTCUT)
  if (!unstage && !stage) return
  if ((stage && group === 'staged') || (unstage && group !== 'staged')) {
    event.preventDefault()
    return
  }
  event.preventDefault()
  if (bulkPending.value) return
  void chooseFileAction(unstage ? 'unstage' : 'stage', path, group)
}

function onSelectedFileShortcut(event: KeyboardEvent): void {
  if (event.defaultPrevented) return
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return
  const unstage = matchesKeyboardShortcut(event, UNSTAGE_SELECTED_FILE_SHORTCUT)
  const stage = matchesKeyboardShortcut(event, STAGE_SELECTED_FILE_SHORTCUT)
  if (!unstage && !stage) return
  if (bulkPending.value || props.selectedKey === null) return
  const row = rows.value.find(item => item.key === props.selectedKey)
  if (row === undefined) return
  if ((stage && row.group === 'staged') || (unstage && row.group !== 'staged')) return
  event.preventDefault()
  void chooseFileAction(unstage ? 'unstage' : 'stage', row.entry.path, row.group)
}
</script>

<template>
  <section
    :aria-label="REPOSITORY_STATUS_COPY.heading"
    :aria-busy="loadState === 'loading' || status === null && stagingError === null"
    class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg font-sans"
    @keydown="onSelectedFileShortcut"
  >
    <template v-if="loadState === 'ready' && valid">
      <GcOwnershipGaps :result="ownership.result.value" :freshness="ownership.freshness.value" />
      <GcFileSearch v-if="!knownClean" v-model="fileQuery" :matched="filtered.length" :total="rows.length" />
      <p v-if="!clean && fileQuery.trim() && !filtered.length" class="p-gc-12 text-gc-12 text-tx3">{{ FILE_SEARCH_COPY.empty }}</p>
      <GcWorkingTreeHeader v-if="!knownClean" :style="{ marginRight: `${scrollbarWidth}px` }" />
      <div v-if="knownClean" data-ui="working-tree-notice" role="status" class="flex items-center gap-gc-8 px-gc-14 py-gc-12 text-gc-12 text-tx2">
        <GcIcon name="check" size="row" class="text-green" aria-hidden="true" />
        <span>{{ REPOSITORY_STATUS_COPY.clean }}</span>
      </div>
      <ul v-else ref="listRef" data-ui="working-tree-scroll" class="min-h-0 flex-1 overflow-y-auto">
        <template v-for="group in REPOSITORY_STATUS_GROUPS" :key="group">
          <li class="border-b border-bd bg-panel">
            <div class="flex h-gc-32 items-center gap-gc-8 px-gc-8 text-gc-11 text-tx2">
              <span>{{ REPOSITORY_STATUS_COPY.groups[group] }} {{ rowsForGroup(group).length }}</span>
              <GcButton v-if="group === 'unstaged'" size="row" :disabled="bulkPending || stageableRows().length === 0" data-stage-all @click="mutateAll('stage')">{{ fileQuery.trim() ? STAGING_COPY.stageFiltered : STAGING_COPY.stageAll }}</GcButton>
              <GcButton v-if="group === 'staged'" size="row" :disabled="bulkPending || unstageableRows().length === 0" data-unstage-all @click="mutateAll('unstage')">{{ fileQuery.trim() ? STAGING_COPY.unstageFiltered : STAGING_COPY.unstageAll }}</GcButton>
            </div>
          </li>
          <GcContextMenu
            v-for="row in rowsForGroup(group)"
            :key="row.key"
            as="li"
            :label="row.entry.path"
            :actions="fileActions(row.group, row.entry.path)"
            @select="chooseFileAction($event, row.entry.path, row.group)"
            @keydown="onFileShortcut($event, row.entry.path, row.group)"
          >
            <GcWorkingTreeRow
              as="div"
              :group="row.group"
              :entry="row.entry"
              :status="row.status"
              :label="row.label"
              :selected="selectedKey === row.key"
              @select="emit('select', row.entry.path, row.group)"
            >
              <template #actions>
                <GcButton
                  size="row"
                  :disabled="bulkPending || stagingPending[stagingKey('file', row.entry.path)]"
                  :data-staging-verb="row.group === 'staged' ? 'unstage' : 'stage'"
                  @click="store.mutateFile(row.entry.path, row.group === 'staged' ? 'unstage' : 'stage')"
                >
                  {{ row.group === 'staged' ? STAGING_COPY.unstage : STAGING_COPY.stage }}
                </GcButton>
              </template>
            </GcWorkingTreeRow>
          </GcContextMenu>
        </template>
      </ul>
    </template>
    <div v-else data-ui="working-tree-notice" class="min-h-0 flex-1 overflow-y-auto">
      <GcEmptyState v-if="loadState === 'idle'" icon="repository" :line="REPOSITORY_STATUS_COPY.idle" />
      <div v-else-if="loadState === 'loading'" />
      <div v-else-if="loadState === 'error'" role="alert">
        <GcEmptyState icon="failed" :line="ipcContractState === 'bindings-out-of-date' ? IPC_CONTRACT_COPY.heading : REPOSITORY_COPY.errorHeading" />
      </div>
      <div v-else-if="status === null && stagingError === null" />
      <GcEmptyState v-else role="alert" icon="failed" :line="REPOSITORY_STATUS_COPY.unavailable" />
    </div>
  </section>
</template>
