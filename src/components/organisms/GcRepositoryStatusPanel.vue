<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref, watch } from 'vue'
import { openPath, revealItemInDir } from '@tauri-apps/plugin-opener'

import GcFileSearch from '@/components/molecules/GcFileSearch.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import { useFuzzyFileSearch } from '@/composables/useFuzzyFileSearch'
import { FILE_SEARCH_COPY } from '@/constants/fileSearch'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcWorkingTreeHeader from '@/components/molecules/GcWorkingTreeHeader.vue'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'
import { useWorkingTreeRows } from '@/composables/useWorkingTreeRows'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'

withDefaults(defineProps<{ selectedKey?: string | null }>(), { selectedKey: null })

const emit = defineEmits<{ select: [path: string, group: RepositoryStatusGroup] }>()

const store = useRepositoryStore()
const { loadState, error, stagingPending, stagingError } = storeToRefs(store)
const { valid, rows, clean } = useWorkingTreeRows()
const { query, filtered } = useFuzzyFileSearch(rows, row => [row.entry.path, row.entry.origPath].filter((path): path is string => typeof path === 'string'))
watch(() => [store.activeTabId, store.repoPath], (current, previous) => {
  if (previous && current.every((value, index) => value === previous[index])) return
  query.value = '' })
const listRef = ref<HTMLElement | null>(null)
const scrollbarWidth = useScrollbarWidth(listRef)
const bulkPending = ref(false)
const bulkProgress = ref<{ verb: 'stage' | 'unstage'; current: number; total: number } | null>(null)
const bulkFailures = ref<Array<{ path: string; message: string }>>([])

const stageableRows = () => rows.value.filter(row => row.group !== 'staged')
const unstageableRows = () => rows.value.filter(row => row.group === 'staged')
const rowsForGroup = (group: RepositoryStatusGroup) => filtered.value.filter(row => row.group === group)

async function mutateAll(kind: 'stage' | 'unstage'): Promise<void> {
  if (bulkPending.value) return
  const targets = (kind === 'stage' ? stageableRows() : unstageableRows()).map(row => row.entry.path)
  if (targets.length === 0) return
  bulkPending.value = true
  bulkFailures.value = []
  bulkProgress.value = { verb: kind, current: 0, total: targets.length }
  try {
    for (const [index, path] of targets.entries()) {
      bulkProgress.value = { verb: kind, current: index + 1, total: targets.length }
      await store.mutateFile(path, kind)
      if (store.stagingError !== null) bulkFailures.value.push({ path, message: store.stagingError.message })
    }
  } finally {
    bulkPending.value = false
    bulkProgress.value = null
  }
}

function fileActions(group: RepositoryStatusGroup, path: string) {
  const verb = group === 'staged' ? 'unstage' : 'stage'
  return [
    { id: verb, label: group === 'staged' ? STAGING_COPY.unstage : STAGING_COPY.stage },
    { id: 'inspect', label: 'Open diff' },
    { id: 'copy-path', label: 'Copy file path' },
    { id: 'separator-files', label: '', separator: true },
    { id: 'ignore', label: 'Ignore' },
    { id: 'stash', label: 'Stash file', disabled: true, disabledReason: 'File-level stashing is not available from this menu yet.' },
    { id: 'external-diff', label: 'Open in external diff tool', disabled: true, disabledReason: 'External diff-tool selection is not connected yet.' },
    { id: 'external-editor', label: 'Open in external editor', disabled: true, disabledReason: 'External editor selection is not connected yet.' },
    { id: 'default-program', label: 'Open file in default program' },
    { id: 'finder', label: 'Show in Finder' },
    { id: 'separator-patch', label: '', separator: true },
    { id: 'patch', label: 'Create patch from file changes', disabled: true, disabledReason: 'Patch export is not available from this menu yet.' },
    { id: 'edit', label: 'Edit file', disabled: true, disabledReason: 'Open the file diff to edit it.' },
    { id: 'delete', label: 'Delete file', disabled: true, disabledReason: `Deleting ${path} is not available from this menu yet.`, destructive: true },
  ]
}

async function chooseFileAction(action: string, path: string, group: RepositoryStatusGroup): Promise<void> {
  if (action === 'stage' || action === 'unstage') await store.mutateFile(path, action)
  else if (action === 'inspect') emit('select', path, group)
  else if (action === 'copy-path') await navigator.clipboard.writeText(path)
  else if (action === 'ignore' && repoPath.value !== null) {
    const result = await commands.ignoreFile(repoPath.value, path)
    if (result.status === 'error') store.stagingError = result.error
    else await Promise.all([store.refreshStagingStatus(), store.loadDiff(false)])
  }
  else if (action === 'default-program' && repoPath.value !== null) await openPath(`${repoPath.value}/${path}`)
  else if (action === 'finder' && repoPath.value !== null) await revealItemInDir(`${repoPath.value}/${path}`)
}

function onFileShortcut(event: KeyboardEvent, path: string, group: RepositoryStatusGroup): void {
  if (event.key !== '+' && event.key !== '=' && event.key !== 'Add' && event.key !== '-' && event.key !== 'Subtract') return
  if (bulkPending.value) return
  event.preventDefault()
  void chooseFileAction(group === 'staged' || event.key === '-' || event.key === 'Subtract' ? 'unstage' : 'stage', path, group)
}

function onSelectedFileShortcut(event: KeyboardEvent): void {
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return
  if (event.key !== '+' && event.key !== '=' && event.key !== 'Add' && event.key !== '-' && event.key !== 'Subtract') return
  if (bulkPending.value || props.selectedKey === null) return
  const row = rows.value.find(item => item.key === props.selectedKey)
  if (row === undefined) return
  event.preventDefault()
  void chooseFileAction(event.key === '-' || event.key === 'Subtract' ? 'unstage' : 'stage', row.entry.path, row.group)
}
</script>

<template>
  <section
    :aria-label="REPOSITORY_STATUS_COPY.heading"
    :aria-busy="loadState === 'loading'"
    class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg font-sans"
    @keydown="onSelectedFileShortcut"
  >
    <p v-if="stagingError" role="alert" class="shrink-0 border-b border-bd px-gc-8 py-gc-6 text-gc-11_5 text-red">{{ stagingError.code }}: {{ stagingError.message }}</p>
      <p v-if="bulkProgress" role="status" class="shrink-0 border-b border-bd px-gc-8 py-gc-6 text-gc-11_5 text-tx2">
        {{ bulkProgress.verb === 'stage' ? STAGING_COPY.stage : STAGING_COPY.unstage }} {{ bulkProgress.current }} of {{ bulkProgress.total }}…
      </p>
      <div v-if="bulkFailures.length > 0" role="alert" class="shrink-0 border-b border-bd px-gc-8 py-gc-6 text-gc-11_5 text-red">
        <p>{{ bulkFailures.length }} file{{ bulkFailures.length === 1 ? '' : 's' }} failed.</p>
        <p v-for="failure in bulkFailures" :key="failure.path">{{ failure.path }}: {{ failure.message }}</p>
      </div>
    <template v-if="loadState === 'ready' && valid">
      <GcFileSearch v-model="query" :matched="filtered.length" :total="rows.length" />
      <p v-if="!clean && query.trim() && !filtered.length" class="p-gc-12 text-gc-12 text-tx3">{{ FILE_SEARCH_COPY.empty }}</p>
      <GcWorkingTreeHeader :style="{ marginRight: `${scrollbarWidth}px` }" />
      <div v-if="clean" data-ui="working-tree-notice" class="min-h-0 flex-1 overflow-y-auto">
        <GcEmptyState icon="check" :line="REPOSITORY_STATUS_COPY.clean" />
      </div>
      <ul v-else ref="listRef" data-ui="working-tree-scroll" class="min-h-0 flex-1 overflow-y-auto">
        <template v-for="group in REPOSITORY_STATUS_GROUPS" :key="group">
          <li class="border-b border-bd bg-panel">
            <div class="flex h-gc-32 items-center gap-gc-8 px-gc-8 text-gc-11 text-tx2">
              <span>{{ REPOSITORY_STATUS_COPY.groups[group] }} {{ rowsForGroup(group).length }}</span>
              <GcButton v-if="group === 'unstaged'" size="row" :disabled="bulkPending || stageableRows().length === 0" data-stage-all @click="mutateAll('stage')">{{ STAGING_COPY.stageAll }}</GcButton>
              <GcButton v-if="group === 'staged'" size="row" :disabled="bulkPending || unstageableRows().length === 0" data-unstage-all @click="mutateAll('unstage')">{{ STAGING_COPY.unstageAll }}</GcButton>
            </div>
          </li>
          <GcContextMenu
            v-for="row in rowsForGroup(group)"
            :key="row.key"
            :actions="fileActions(row.group, row.entry.path)"
            @select="chooseFileAction($event, row.entry.path, row.group)"
            @keydown="onFileShortcut($event, row.entry.path, row.group)"
          >
            <GcWorkingTreeRow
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
      <GcEmptyState v-else-if="loadState === 'loading'" icon="clock" :line="REPOSITORY_COPY.loading" />
      <div v-else-if="loadState === 'error'" role="alert">
        <GcEmptyState icon="failed" :line="REPOSITORY_COPY.errorHeading" :detail="error?.message ?? SHELL_COPY.ipcFailed" />
        <p v-if="error" class="px-gc-8 pb-gc-12 font-mono text-gc-11 text-red">{{ error.code }}</p>
      </div>
      <GcEmptyState v-else role="alert" icon="failed" :line="REPOSITORY_STATUS_COPY.unavailable" :detail="SHELL_COPY.invalidDto" />
    </div>
  </section>
</template>
