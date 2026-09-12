<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import { parseProviderPatch } from '@/composables/useProviderPatch'
import { patchDownloadFileName } from '@/composables/usePatchDownloadName'
import { DIFF_NEXT_HUNK_SHORTCUT, DIFF_PREVIOUS_HUNK_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS, reviewDiffKindLabel } from '@/constants/reviewDiff'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import type { ProviderChangedFile } from '@/types/generated/bindings'

const props = defineProps<{ files: readonly ProviderChangedFile[]; selectedPath?: string | null }>()
const emit = defineEmits<{ selectedPath: [value: string | null] }>()

const preferences = useReviewDiffPreferencesStore()
const { mode } = storeToRefs(preferences)

const resolvedIndex = computed(() => {
  const index = props.files.findIndex(file => file.path === props.selectedPath)
  if (index >= 0) return index
  return props.files.length > 0 ? 0 : -1
})
const selectedFile = computed<ProviderChangedFile | null>(() => resolvedIndex.value >= 0 ? props.files[resolvedIndex.value] ?? null : null)
const hunks = computed(() => parseProviderPatch(selectedFile.value?.patch ?? null))

function selectPath(path: string | null): void {
  emit('selectedPath', path)
}

const fileButtons = ref<(HTMLButtonElement | null)[]>([])
function setFileButtonRef(instance: Element | ComponentPublicInstance | null, index: number): void {
  fileButtons.value[index] = instance instanceof HTMLButtonElement ? instance : null
}
function focusFile(index: number): void {
  void nextTick(() => fileButtons.value[index]?.focus())
}
function stepFile(delta: number): void {
  if (props.files.length === 0) return
  const next = (resolvedIndex.value + delta + props.files.length) % props.files.length
  selectPath(props.files[next]!.path)
  focusFile(next)
}
function onFileListKeydown(event: KeyboardEvent): void {
  if (props.files.length === 0) return
  if (event.key === 'ArrowDown') { event.preventDefault(); stepFile(1) }
  else if (event.key === 'ArrowUp') { event.preventDefault(); stepFile(-1) }
  else if (event.key === 'Home') { event.preventDefault(); selectPath(props.files[0]!.path); focusFile(0) }
  else if (event.key === 'End') { event.preventDefault(); const last = props.files.length - 1; selectPath(props.files[last]!.path); focusFile(last) }
}

const openHunks = ref<Set<number>>(new Set())
const activeHunkIndex = ref(0)
watch(hunks, list => { openHunks.value = new Set(list.map((_, index) => index)); activeHunkIndex.value = 0 }, { immediate: true })
function isHunkOpen(index: number): boolean { return openHunks.value.has(index) }
function onHunkToggle(index: number, event: Event): void {
  const open = (event.target as HTMLDetailsElement).open
  const next = new Set(openHunks.value)
  if (open) next.add(index)
  else next.delete(index)
  openHunks.value = next
}

const hunkSummaries = ref<(HTMLElement | null)[]>([])
function setHunkSummaryRef(instance: Element | ComponentPublicInstance | null, index: number): void {
  hunkSummaries.value[index] = instance instanceof HTMLElement ? instance : null
}
function focusHunk(index: number): void {
  if (hunks.value.length === 0) return
  const clamped = Math.max(0, Math.min(index, hunks.value.length - 1))
  activeHunkIndex.value = clamped
  const next = new Set(openHunks.value)
  next.add(clamped)
  openHunks.value = next
  void nextTick(() => hunkSummaries.value[clamped]?.focus())
}
function goToHunk(delta: number): void {
  focusHunk(activeHunkIndex.value + delta)
}
function onDiffPaneKeydown(event: KeyboardEvent): void {
  if (matchesKeyboardShortcut(event, DIFF_PREVIOUS_HUNK_SHORTCUT)) { event.preventDefault(); goToHunk(-1) }
  else if (matchesKeyboardShortcut(event, DIFF_NEXT_HUNK_SHORTCUT)) { event.preventDefault(); goToHunk(1) }
}

function downloadPatch(): void {
  const file = selectedFile.value
  if (file === null || file.patch === null) return
  const blob = new Blob([file.patch], { type: 'text/x-diff' })
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = patchDownloadFileName(file.path)
  anchor.click()
  setTimeout(() => URL.revokeObjectURL(url), 0)
}
</script>

<template>
  <section :aria-label="REVIEW_DIFF_COPY.files" class="flex min-h-0 min-w-0 flex-1 flex-col gap-gc-12 text-tx">
    <div class="flex flex-wrap items-center gap-gc-8 border-b border-bd pb-gc-8">
      <GcSettingsSegmented :label="REVIEW_DIFF_COPY.viewMode" :model-value="mode" :options="REVIEW_DIFF_MODE_OPTIONS" @update:model-value="preferences.setMode($event)" />
      <div class="flex items-center gap-gc-4">
        <GcButton :disabled="files.length === 0" @click="stepFile(-1)">{{ REVIEW_DIFF_COPY.previousFile }}</GcButton>
        <GcButton :disabled="files.length === 0" @click="stepFile(1)">{{ REVIEW_DIFF_COPY.nextFile }}</GcButton>
      </div>
      <div class="flex items-center gap-gc-4">
        <GcButton :disabled="hunks.length === 0" @click="goToHunk(-1)">{{ REVIEW_DIFF_COPY.previousHunk }}</GcButton>
        <GcButton :disabled="hunks.length === 0" @click="goToHunk(1)">{{ REVIEW_DIFF_COPY.nextHunk }}</GcButton>
      </div>
      <GcButton class="ml-auto" :disabled="selectedFile === null || selectedFile.patch === null" @click="downloadPatch">{{ REVIEW_DIFF_COPY.downloadPatch }}</GcButton>
    </div>
    <div class="grid min-h-0 min-w-0 flex-1 grid-cols-[minmax(160px,28%)_minmax(0,1fr)] gap-gc-12">
      <GcIsland role="listbox" :aria-label="REVIEW_DIFF_COPY.files" class="flex min-h-0 flex-col gap-gc-2 overflow-y-auto p-gc-8" tabindex="0" @keydown="onFileListKeydown">
        <button v-for="(item, index) in files" :key="item.path" :ref="instance => setFileButtonRef(instance, index)" type="button" role="option" :aria-selected="index === resolvedIndex" :tabindex="index === resolvedIndex ? 0 : -1"
          class="flex min-w-0 items-center justify-between gap-gc-8 rounded-gc-6 p-gc-8 text-left text-gc-12" :class="index === resolvedIndex ? 'bg-elev2 text-ac' : 'text-tx2'" @click="selectPath(item.path)">
          <span class="min-w-0 break-words">{{ item.path }}</span>
          <small class="shrink-0 text-tx3">{{ reviewDiffKindLabel(item.kind) }}</small>
        </button>
        <p v-if="files.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.noFiles }}</p>
      </GcIsland>
      <GcIsland data-ui="pr-diff-pane" class="flex min-h-0 min-w-0 flex-col overflow-y-auto" @keydown="onDiffPaneKeydown">
        <template v-if="selectedFile">
          <header class="flex flex-wrap items-center gap-gc-8 border-b border-bd p-gc-12 text-gc-12">
            <span class="min-w-0 break-words font-mono">
              <template v-if="selectedFile.previousPath && selectedFile.previousPath !== selectedFile.path">{{ selectedFile.previousPath }} → </template>{{ selectedFile.path }}
            </span>
            <span class="text-tx3">{{ reviewDiffKindLabel(selectedFile.kind) }}</span>
            <span v-if="selectedFile.additions !== null" class="text-diff-addition">+{{ selectedFile.additions }}</span>
            <span v-if="selectedFile.deletions !== null" class="text-diff-deletion">−{{ selectedFile.deletions }}</span>
          </header>
          <p v-if="selectedFile.binary" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.binary }}</p>
          <p v-else-if="selectedFile.patch === null" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.patchUnavailable }}</p>
          <p v-else-if="hunks.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.noHunks }}</p>
          <div v-else class="flex min-w-0 flex-col gap-gc-8 p-gc-8">
            <details v-for="(hunk, index) in hunks" :key="index" :open="isHunkOpen(index)" class="min-w-0 overflow-hidden rounded-gc-6 border border-bd" @toggle="onHunkToggle(index, $event)">
              <summary :ref="instance => setHunkSummaryRef(instance, index)" class="cursor-pointer select-none break-words bg-elev p-gc-8 font-mono text-gc-11 text-tx2 focus-visible:outline focus-visible:outline-ac" @click="activeHunkIndex = index">
                {{ REVIEW_DIFF_COPY.hunkSummary(index + 1, hunks.length) }} · {{ hunk.header }}
              </summary>
              <GcDiffHunk v-if="isHunkOpen(index)" :hunk="hunk" :mode="mode" />
            </details>
          </div>
        </template>
        <p v-else class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.selectFile }}</p>
      </GcIsland>
    </div>
  </section>
</template>
