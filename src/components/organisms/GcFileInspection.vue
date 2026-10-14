<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { onScopeDispose, ref, watch } from 'vue'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import { FILE_INSPECTION_COPY as COPY } from '@/constants/fileInspection'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { DiffFile, DiffTarget, FileBlame, FileHistoryEntry, JobId } from '@/types/generated/bindings'
import { errorMessage, isSchedulerSaturated } from '@/utils/ipcError'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { issueJobId } from '@/utils/jobId'

const props = defineProps<{ repoPath: string | null; path: string | null; revision: string | null; scrollContainer?: HTMLElement | null }>()
const emit = defineEmits<{ navigate: [sha: string] }>()
const mode = ref<'history' | 'blame' | null>(null)
const history = ref<FileHistoryEntry[]>([])
const blame = ref<FileBlame | null>(null)
const diff = ref<DiffFile | null>(null)
const diffPath = ref<string | null>(null)
const diffTarget = ref<DiffTarget | null>(null)
const busy = ref(false)
const failure = ref<string | null>(null)
const cancelled = ref(false)
const activeRead = ref<{ repoPath: string; path: string; revision: string; mode: 'history' | 'blame' | 'diff'; request: number } | null>(null)
const activeJob = ref<JobId | null>(null)
let generation = 0
const blameQueryKey = `file-blame-${crypto.randomUUID()}`
const readCommands = commandsForOwner({})
const messages = useMessagesStore()
function fail(reason: string): void {
  failure.value = reason
  messages.add({ key: `file-inspection:${props.repoPath}:${props.path}`, severity: 'error', source: COPY.unavailable, text: COPY.unavailable, detail: reason })
}

useBackgroundStatusTask({ kind: 'component-progress', active: () => busy.value,
  repoPath: () => activeRead.value?.repoPath ?? null,
  subject: () => activeRead.value === null ? null : activeRead.value.mode === 'history' ? COPY.historyTask
    : activeRead.value.mode === 'blame' ? COPY.blameTask : COPY.diffTask,
  identityKey: () => activeRead.value === null ? null : JSON.stringify([
    activeRead.value.path, activeRead.value.revision, activeRead.value.mode, activeRead.value.request,
  ]), job: () => activeJob.value, publishMessage: false,
  failure: () => failure.value, cancelled: () => cancelled.value })

function cancelActiveJob(): void {
  const job = activeJob.value
  activeJob.value = null
  if (job !== null) void commands.cancelJob({ job, reason: 'requestedByUser' }).catch(() => undefined)
}
onScopeDispose(cancelActiveJob)

watch(() => [props.repoPath, props.path, props.revision], () => {
  generation += 1
  cancelActiveJob()
  mode.value = null
  history.value = []
  blame.value = null
  diff.value = null
  diffPath.value = null
  diffTarget.value = null
  cancelled.value = true
  busy.value = false
  activeRead.value = null
  failure.value = null
})

async function open(modeName: 'history' | 'blame', revision = props.revision, path = props.path): Promise<void> {
  const repo = props.repoPath
  const request = ++generation
  cancelActiveJob()
  mode.value = modeName
  history.value = []
  blame.value = null
  diff.value = null
  diffPath.value = null
  failure.value = null
  cancelled.value = false
  if (repo === null || path === null || revision === null) {
    cancelled.value = true
    busy.value = false
    activeRead.value = null
    fail(COPY.unavailable)
    return
  }
  activeRead.value = { repoPath: repo, path, revision, mode: modeName, request }
  busy.value = true
  try {
    if (modeName === 'history') {
      const result = await commands.getFileHistory(repo, path, revision)
      if (request !== generation) return
      if (result.status === 'error') { if (!isSchedulerSaturated(result.error)) fail(result.error.message); return }
      history.value = result.data
    } else {
      const job = await issueJobId(blameQueryKey)
      if (request !== generation) return
      activeJob.value = job
      const result = await readCommands.getFileBlame(repo, path, revision, job)
      if (request !== generation) return
      if (isSuperseded(result)) { cancelled.value = true; return }
      if (result.status === 'error') { if (!isSchedulerSaturated(result.error)) fail(result.error.message); return }
      blame.value = result.data
    }
  } catch (reason: unknown) {
    if (request === generation && !isSchedulerSaturated(reason)) fail(errorMessage(reason, COPY.unavailable))
  } finally {
    if (request === generation) { busy.value = false; activeJob.value = null }
  }
}

async function openDiff(entry: FileHistoryEntry): Promise<void> {
  const repo = props.repoPath
  if (repo === null) { fail(COPY.unavailable); return }
  const request = ++generation
  cancelActiveJob()
  const target: DiffTarget = entry.parentSha === null
    ? { kind: 'emptyTreeToTree', newSha: entry.sha }
    : { kind: 'treeToTree', oldSha: entry.parentSha, newSha: entry.sha }
  cancelled.value = false
  activeRead.value = { repoPath: repo, path: entry.path, revision: entry.sha, mode: 'diff', request }
  failure.value = null
  busy.value = true
  diff.value = null
  diffPath.value = null
  try {
    const result = await readCommands.getDiffFile(repo, target, entry.path, null)
    if (request !== generation) return
    if (isSuperseded(result)) { cancelled.value = true; return }
    if (result.status === 'error') { if (!isSchedulerSaturated(result.error)) fail(result.error.message); return }
    diff.value = result.data
    diffPath.value = entry.path
    diffTarget.value = target
  } catch (reason: unknown) {
    if (request === generation && !isSchedulerSaturated(reason)) fail(errorMessage(reason, COPY.unavailable))
  } finally {
    if (request === generation) busy.value = false
  }
}
</script>

<template>
  <section v-if="path !== null" class="border-t border-bd px-gc-16 py-gc-12" data-file-inspection>
    <div class="flex gap-gc-8">
      <GcButton size="textSm" variant="link" type="button" @click="open('history')">{{ COPY.history }}</GcButton>
      <GcButton size="textSm" variant="link" type="button" @click="open('blame')">{{ COPY.blame }}</GcButton>
    </div>
    <div v-if="mode === 'history' && !busy && failure === null" class="mt-gc-8">
      <GcEmptyState v-if="history.length === 0" icon="clock" :line="COPY.noHistory" />
      <div v-for="entry in history" :key="entry.sha" class="flex gap-gc-8 py-gc-4 text-gc-12">
        <GcButton size="text" variant="link" type="button" class="font-mono" @click="emit('navigate', entry.sha)"><GcOidToken :oid="entry.sha" mode="short" /></GcButton>
        <GcButton unstyled type="button" class="min-w-0 flex-1 truncate text-left text-tx" :title="COPY.openDiff" @click="openDiff(entry)">{{ entry.summary }}</GcButton>
        <time class="text-tx3">{{ new Date(entry.timestamp * MILLISECONDS_PER_SECOND).toLocaleDateString() }}</time>
      </div>
    </div>
    <GcCommitDiffPreview v-if="diff !== null && diffPath !== null && diffTarget !== null && repoPath !== null && mode === 'history'"
      :file="diff" :path="diffPath" :repo-path="repoPath" :target="diffTarget" :scroll-container="scrollContainer" />
    <div v-if="mode === 'blame' && !busy && failure === null" class="mt-gc-8 overflow-x-auto">
      <GcEmptyState v-if="blame?.lines.length === 0" icon="file" :line="COPY.noLines" />
      <div v-for="line in blame?.lines ?? []" :key="line.number" class="flex gap-gc-8 font-mono text-gc-11_5 whitespace-pre">
        <span class="text-tx3">{{ line.number }}</span>
        <GcButton size="text" variant="link" type="button" @click="emit('navigate', line.sha)"><GcOidToken :oid="line.sha" mode="short" /></GcButton>
        <time class="text-tx3">{{ new Date(line.timestamp * MILLISECONDS_PER_SECOND).toLocaleDateString() }}</time>
        <span class="text-tx2">{{ line.summary }}</span>
        <span class="text-tx">{{ line.content }}</span>
        <GcButton size="text" variant="link" v-if="line.parentSha !== null && line.parentPath !== null" type="button" class="text-accent underline" :title="COPY.before"
          @click="open('blame', line.parentSha, line.parentPath)">{{ COPY.before }}</GcButton>
      </div>
    </div>
  </section>
</template>
