<script setup lang="ts">
import { ref, watch } from 'vue'
import GcCommitDiffPreview from '@/components/molecules/GcCommitDiffPreview.vue'
import { FILE_INSPECTION_COPY as COPY, FILE_INSPECTION_SHA_PREFIX_LENGTH, SECONDS_TO_MILLISECONDS } from '@/constants/fileInspection'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { DiffFile, DiffTarget, FileBlame, FileHistoryEntry } from '@/types/generated/bindings'
import { errorMessage, isSchedulerSaturated } from '@/utils/ipcError'
import { useToastStore } from '@/stores/toasts'

const props = defineProps<{ repoPath: string | null; path: string | null; revision: string | null }>()
const emit = defineEmits<{ navigate: [sha: string] }>()
const mode = ref<'history' | 'blame' | null>(null)
const history = ref<FileHistoryEntry[]>([])
const blame = ref<FileBlame | null>(null)
const diff = ref<DiffFile | null>(null)
const diffPath = ref<string | null>(null)
const diffTarget = ref<DiffTarget | null>(null)
const busy = ref(false)
const failure = ref<string | null>(null)
let generation = 0
const readCommands = commandsForOwner({})
const toasts = useToastStore()
function fail(reason: string): void {
  failure.value = reason
  toasts.show({ key: `file-inspection:${props.repoPath}:${props.path}`, kind: 'error', message: COPY.unavailable, details: reason })
}

watch(() => [props.repoPath, props.path, props.revision], () => {
  generation += 1
  mode.value = null
  history.value = []
  blame.value = null
  diff.value = null
  diffPath.value = null
  diffTarget.value = null
  busy.value = false
  failure.value = null
})

async function open(modeName: 'history' | 'blame', revision = props.revision, path = props.path): Promise<void> {
  const repo = props.repoPath
  const request = ++generation
  mode.value = modeName
  history.value = []
  blame.value = null
  diff.value = null
  diffPath.value = null
  failure.value = null
  if (repo === null || path === null || revision === null) {
    failure.value = COPY.unavailable
    return
  }
  busy.value = true
  try {
    if (modeName === 'history') {
      const result = await commands.getFileHistory(repo, path, revision)
      if (request !== generation) return
      if (result.status === 'error') { if (!isSchedulerSaturated(result.error)) fail(result.error.message); return }
      history.value = result.data
    } else {
      const result = await commands.getFileBlame(repo, path, revision)
      if (request !== generation) return
      if (result.status === 'error') { if (!isSchedulerSaturated(result.error)) fail(result.error.message); return }
      blame.value = result.data
    }
  } catch (reason: unknown) {
    if (request === generation && !isSchedulerSaturated(reason)) fail(errorMessage(reason, COPY.unavailable))
  } finally {
    if (request === generation) busy.value = false
  }
}

async function openDiff(entry: FileHistoryEntry): Promise<void> {
  const repo = props.repoPath
  if (repo === null) { failure.value = COPY.unavailable; return }
  const request = ++generation
  const target: DiffTarget = entry.parentSha === null
    ? { kind: 'emptyTreeToTree', newSha: entry.sha }
    : { kind: 'treeToTree', oldSha: entry.parentSha, newSha: entry.sha }
  busy.value = true
  failure.value = null
  diff.value = null
  diffPath.value = null
  try {
    const result = await readCommands.getDiffFile(repo, target, entry.path, null)
    if (request !== generation || isSuperseded(result)) return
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
      <button type="button" class="text-gc-12 text-accent underline" @click="open('history')">{{ COPY.history }}</button>
      <button type="button" class="text-gc-12 text-accent underline" @click="open('blame')">{{ COPY.blame }}</button>
    </div>
    <p v-if="busy" class="mt-gc-8 text-gc-12 text-tx2">{{ COPY.loading }}</p>
    <p v-if="failure !== null" role="status" class="mt-gc-8 text-gc-12 text-tx2">{{ COPY.unavailable }}</p>
    <div v-if="mode === 'history' && !busy && failure === null" class="mt-gc-8">
      <p v-if="history.length === 0" class="text-gc-12 text-tx2">{{ COPY.noHistory }}</p>
      <div v-for="entry in history" :key="entry.sha" class="flex gap-gc-8 py-gc-4 text-gc-12">
        <button type="button" class="font-mono text-accent underline" @click="emit('navigate', entry.sha)">{{ entry.sha.slice(0, FILE_INSPECTION_SHA_PREFIX_LENGTH) }}</button>
        <button type="button" class="min-w-0 flex-1 truncate text-left text-tx" :title="COPY.openDiff" @click="openDiff(entry)">{{ entry.summary }}</button>
        <time class="text-tx3">{{ new Date(entry.timestamp * SECONDS_TO_MILLISECONDS).toLocaleDateString() }}</time>
      </div>
    </div>
    <GcCommitDiffPreview v-if="diff !== null && diffPath !== null && diffTarget !== null && repoPath !== null && mode === 'history'"
      :file="diff" :path="diffPath" :repo-path="repoPath" :target="diffTarget" />
    <div v-if="mode === 'blame' && !busy && failure === null" class="mt-gc-8 overflow-x-auto">
      <p v-if="blame?.lines.length === 0" class="text-gc-12 text-tx2">{{ COPY.noLines }}</p>
      <div v-for="line in blame?.lines ?? []" :key="line.number" class="flex gap-gc-8 font-mono text-gc-11_5 whitespace-pre">
        <span class="text-tx3">{{ line.number }}</span>
        <button type="button" class="text-accent underline" :title="line.summary" @click="emit('navigate', line.sha)">{{ line.sha.slice(0, FILE_INSPECTION_SHA_PREFIX_LENGTH) }}</button>
        <time class="text-tx3">{{ new Date(line.timestamp * SECONDS_TO_MILLISECONDS).toLocaleDateString() }}</time>
        <span class="text-tx2">{{ line.summary }}</span>
        <span class="text-tx">{{ line.content }}</span>
        <button v-if="line.parentSha !== null && line.parentPath !== null" type="button" class="text-accent underline" :title="COPY.before"
          @click="open('blame', line.parentSha, line.parentPath)">{{ COPY.before }}</button>
      </div>
    </div>
  </section>
</template>
