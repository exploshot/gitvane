<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { storeToRefs } from 'pinia'
import { computed, onScopeDispose, ref, watch } from 'vue'

import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcCommitHash from '@/components/molecules/GcCommitHash.vue'
import GcCommitIdentity from '@/components/molecules/GcCommitIdentity.vue'
import GcFileInspection from '@/components/organisms/GcFileInspection.vue'
import GcCommitStatSummary from '@/components/molecules/GcCommitStatSummary.vue'
import { diffFilePath } from '@/composables/useDiffStats'
import { commitDiffTarget } from '@/composables/useDiffTarget'
import { useDiffFileStats } from '@/composables/useDiffFileStats'
import { useDiffStatsViewport } from '@/composables/useDiffStatsViewport'
import { useWorkdirFileOpener } from '@/composables/useWorkdirFileOpener'
import { REPOSITORY_COPY } from '@/constants/copy'
import { COMMIT_HASH_COPY } from '@/constants/commitHash'
import { CONTEXT_MENU_COPY, disabledItem, menuItem, menuSeparator } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { REPOSITORY_INSPECTOR_COPY } from '@/constants/repositoryInspector'
import { useRepositoryStore } from '@/stores/repository'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'

const props = withDefaults(defineProps<{ now: number; inlineDiff?: boolean; scrollContainer?: HTMLElement | null }>(), { inlineDiff: true })

const emit = defineEmits<{ navigate: [sha: string]; selectFile: [path: string] }>()

const store = useRepositoryStore()
const historyPurge = useHistoryPurgeStore()
const toasts = useToastStore()
function reportHashCopyFailure(sha: string): void {
  toasts.show({ key: `commit-hash:${sha}`, kind: 'error', message: COMMIT_HASH_COPY.failed })
}
function dismissHashCopyFailure(sha: string): void {
  useMessagesStore().dismissKey(`commit-hash:${sha}`)
}
const {
  selectedCommit, selectedSha, selectedPath, selectedDiffFile,
  commitDiffFileSummaries, commitDiffLoadState, commitDiffError,
} = storeToRefs(store)

const pathedFiles = computed(() => commitDiffFileSummaries.value.flatMap((file) => {
  const path = diffFilePath(file)
  return path === null ? [] : [{ file, path }]
}))
const fileStats = useDiffFileStats()
const { stats: counts } = fileStats
const fileList = ref<HTMLElement | null>(null)
const scrollContainer = computed(() => props.scrollContainer ?? fileList.value)
const viewport = useDiffStatsViewport(scrollContainer, fileStats.prioritize)
watch(commitDiffFileSummaries, viewport.refresh, { flush: 'post' })
watch(commitDiffLoadState, state => { if (state === 'loading') fileStats.pause(); else fileStats.resume() })
watch(() => [store.activeTabId, store.repoPath, store.commitDiffGeneration, commitDiffFileSummaries.value] as const,
  (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    if (!previous || current[0] !== previous[0] || current[1] !== previous[1]) fileStats.stop()
    else fileStats.invalidate()
    const path = store.repoPath
    const commit = selectedCommit.value
    if (path === null || commit === undefined) { fileStats.stop(); return }
    const owner = store.activeTabId
    const generation = store.commitDiffGeneration
    fileStats.start(path, commitDiffTarget(commit), commitDiffFileSummaries.value,
      () => store.activeTabId === owner && store.repoPath === path && store.commitDiffGeneration === generation, true)
    if (store.commitDiffLoadState === 'loading') fileStats.pause()
    else if (selectedDiffFile.value !== undefined) fileStats.hydrate(selectedDiffFile.value)
  }, { immediate: true, flush: 'sync' })
watch(selectedDiffFile, file => { if (file !== undefined && commitDiffLoadState.value !== 'loading') fileStats.hydrate(file) }, { immediate: true })
watch(selectedPath, path => { if (path !== null) fileStats.prioritize([path]) })
onScopeDispose(fileStats.stop)
const stats = computed(() => {
  let additions = 0
  let deletions = 0
  for (const entry of pathedFiles.value) {
    const count = counts.value[entry.path]
    if (count?.kind !== 'ready') return null
    additions += count.additions
    deletions += count.deletions
  }
  return { additions, deletions }
})
const selectedFilePath = computed(() => {
  const file = selectedDiffFile.value
  return file === undefined ? null : diffFilePath(file)
})
const selectedCommitTarget = computed(() => selectedCommit.value === undefined
  ? undefined : commitDiffTarget(selectedCommit.value))

const { open: openWorkdirFile, reveal: revealWorkdirFile } = useWorkdirFileOpener(REPOSITORY_INSPECTOR_COPY.changedFiles)

const { labels, unavailable } = CONTEXT_MENU_COPY

function fileActions(path: string): ContextMenuAction[] {
  return [
    menuItem('inspect', labels.openDiff),
    menuItem('copy-path', labels.copyFilePath),
    menuItem('purge-history', HISTORY_PURGE_COPY.action, true),
    menuItem('default-program', labels.openInDefaultProgram),
    menuItem('finder', labels.showInFinder),
    menuSeparator('separator'),
    disabledItem('patch', labels.createPatchFromFile, unavailable.patchExport),
    disabledItem('edit', labels.editFile, unavailable.committedFiles),
    disabledItem('delete', labels.deleteFile, unavailable.deleteFile(path), true),
  ]
}

async function selectFile(path: string): Promise<void> {
  emit('selectFile', path)
  await store.selectPath(path)
}

async function chooseFileAction(action: string, path: string): Promise<void> {
  if (action === 'inspect') await selectFile(path)
  else if (action === 'copy-path') {
    try {
      await navigator.clipboard.writeText(path)
      useMessagesStore().dismissKey(`commit-file-copy-path:${path}`)
    } catch (reason: unknown) {
      toasts.show({ key: `commit-file-copy-path:${path}`, kind: 'error', message: errorMessage(reason, CONTEXT_MENU_COPY.copyPathFailed) })
    }
  }
  else if (action === 'purge-history' && store.repoPath !== null) historyPurge.open(store.repoPath, [path])
  else if (action === 'default-program' && store.repoPath !== null) await openWorkdirFile(store.repoPath, path)
  else if (action === 'finder' && store.repoPath !== null) await revealWorkdirFile(store.repoPath, path)
}
</script>

<template>
  <aside
    ref="fileList"
    class="flex w-gc-392 shrink-0 flex-col border-l border-bd bg-panel"
    :class="{ 'overflow-y-auto': props.scrollContainer == null }"
  >
    <div v-if="selectedCommit === undefined">
      <GcEmptyState
        icon="clock"
        :line="selectedSha === null ? REPOSITORY_COPY.noSelection : ''"
        :detail="selectedSha === null ? undefined : REPOSITORY_INSPECTOR_COPY.selectedCommitGuidance"
      />
      <p v-if="selectedSha !== null" class="break-all px-gc-16 pb-gc-12 font-mono text-gc-11_5 text-tx2"><GcOidToken :oid="selectedSha" mode="full" /></p>
    </div>
    <template v-else>
      <div class="px-gc-16 pt-gc-16">
        <h2 class="text-gc-14_5 font-semibold leading-gc-subject text-tx">
          <GcIssueText :text="selectedCommit.summary" />
        </h2>
        <GcCommitIdentity
          class="mt-gc-12"
          :signature="selectedCommit.author"
          :now="now"
        />
        <dl class="mt-gc-12 flex flex-col gap-gc-4 font-mono text-gc-11_5">
          <div class="flex items-center gap-gc-8">
            <dt class="w-gc-44 shrink-0 text-tx3">
              {{ REPOSITORY_COPY.commitLabel }}
            </dt>
            <dd data-commit-sha>
              <GcCommitHash
                :sha="selectedCommit.sha"
                @navigate="emit('navigate', $event)"
                @copy-failure="reportHashCopyFailure"
                @copy-success="dismissHashCopyFailure"
              />
            </dd>
          </div>
          <div
            v-for="(parent, index) in selectedCommit.parents"
            :key="parent"
            class="flex items-center gap-gc-8"
          >
            <dt class="shrink-0 text-tx3">
              <GcTooltip :text="index === 0 ? COMMIT_HASH_COPY.previousHint : COMMIT_HASH_COPY.mergedHint">
                <span class="cursor-help underline decoration-dotted underline-offset-2">
                  {{ index === 0 ? COMMIT_HASH_COPY.previous : COMMIT_HASH_COPY.merged }}
                </span>
              </GcTooltip>
            </dt>
            <dd data-parent-sha>
              <GcCommitHash
                :sha="parent"
                :explanation="index === 0 ? COMMIT_HASH_COPY.previousHint : COMMIT_HASH_COPY.mergedHint"
                @navigate="emit('navigate', $event)"
                @copy-failure="reportHashCopyFailure"
                @copy-success="dismissHashCopyFailure"
              />
            </dd>
          </div>
          <div
            v-if="selectedCommit.parents.length === 0"
            class="flex items-center gap-gc-8"
          >
            <dt class="w-gc-44 shrink-0 text-tx3">
              {{ REPOSITORY_COPY.parentLabel }}
            </dt>
            <dd
              data-parent-sha
              class="text-tx2"
            >
              {{ REPOSITORY_COPY.rootCommit }}
            </dd>
          </div>
        </dl>
        <p
          v-if="selectedCommit.parents.length === 0"
          class="mt-gc-8 text-gc-11_5 text-tx2"
          data-root-commit-comparison
        >
          {{ REPOSITORY_COPY.rootCommitDiff }}
        </p>
        <p
          v-if="selectedCommit.parents.length > 1"
          class="mt-gc-8 text-gc-11_5 text-tx2"
        >
          {{ COMMIT_HASH_COPY.mergeExplanation }}
        </p>
        <p v-if="selectedCommit.body" class="my-gc-12 whitespace-pre-wrap text-gc-12_5 leading-gc-commit-body text-tx2">
          <GcIssueText :text="selectedCommit.body" />
        </p>
      </div>
      <GcSectionHeader variant="eyebrow" as="h3" :title="REPOSITORY_INSPECTOR_COPY.changedFiles" class="mt-gc-12 border-t border-bd px-gc-16 pt-gc-12" />
      <div v-if="commitDiffLoadState === 'loading' && pathedFiles.length === 0" />
      <p
        v-else-if="commitDiffError !== null && pathedFiles.length === 0"
        class="px-gc-16 py-gc-12 text-gc-12"
      >
        <GcButton size="text" variant="link" type="button" data-commit-diff-retry class="ml-gc-8" @click="store.retryCommitDiff()">{{ REPOSITORY_COPY.retry }}</GcButton>
      </p>
      <GcEmptyState
        v-else-if="pathedFiles.length === 0"
        icon="file"
        :line="REPOSITORY_COPY.noFiles"
      />
      <template v-else>
        <GcCommitStatSummary
          v-if="stats !== null"
          :file-count="pathedFiles.length"
          :stats="stats"
        />
        <p
          v-else
          class="px-gc-16 py-gc-8 text-gc-12 text-tx3"
        >
          {{ REPOSITORY_COPY.files(pathedFiles.length) }}
        </p>
        <p
          v-if="commitDiffError !== null"
          class="px-gc-16 text-gc-12"
        >
          <GcButton size="text" variant="link" type="button" data-commit-diff-retry class="ml-gc-8" :disabled="commitDiffLoadState === 'loading'" @click="store.retryCommitDiff()">{{ REPOSITORY_COPY.retry }}</GcButton>
        </p>
        <div class="py-gc-6" data-diff-stats-list>
          <GcContextMenu
            v-for="entry in pathedFiles"
            :key="entry.path"
            :label="entry.path"
            :actions="fileActions(entry.path)"
            @select="chooseFileAction($event, entry.path)"
          >
            <GcCommitFileRow
              :file="entry.file"
              :path="entry.path"
              :stats="counts[entry.path]"
              :updating="fileStats.updating.value.has(entry.path)"
              :selected="entry.path === selectedPath"
              @select="selectFile"
            />
          </GcContextMenu>
        </div>
        <GcCommitDiffPreview
          v-if="inlineDiff && selectedDiffFile !== undefined && selectedFilePath !== null"
          :file="selectedDiffFile"
          :repo-path="store.repoPath"
          :path="selectedFilePath"
          :target="selectedCommitTarget"
          :scroll-container="scrollContainer"
        />
        <GcEmptyState
          v-else-if="inlineDiff"
          icon="file"
          :line="REPOSITORY_COPY.noFileSelection"
        />
        <GcFileInspection
          :repo-path="store.repoPath"
          :path="selectedPath"
          :revision="selectedCommit.sha"
          :scroll-container="scrollContainer"
          @navigate="emit('navigate', $event)"
        />
      </template>
    </template>
  </aside>
</template>
