<script setup lang="ts">
import { computed, nextTick, ref, toRef, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { useReviewFileTree } from '@/composables/useReviewFileTree'
import type { ReviewFileTreeRow } from '@/composables/useReviewFileTree'
import { REVIEW_DISCLOSURE_ICONS, REVIEW_TREE_INDENT_PX } from '@/constants/reviewAnalysis'
import { REVIEW_FILE_LIST_OVERSCAN_ROWS, REVIEW_FILE_PATH_TRUNCATE_LENGTH, REVIEW_FILE_ROW_HEIGHT_PX, reviewDiffKindLabel, truncateMiddlePath } from '@/constants/reviewDiff'
import { REVIEW_FILE_TREE_COPY } from '@/constants/reviewFileTree'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
import type { ProviderChangedFile } from '@/types/generated/bindings'

const props = defineProps<{ scopedFiles: readonly ProviderChangedFile[]; resolvedIndex: number;
  files: readonly ProviderChangedFile[]; filesTruncated?: number; expectedFileCount?: number | null;
  filesPageError?: string | null; stackScope?: ReviewStackScope | null }>()
const emit = defineEmits<{ selectedPath: [path: string | null]; clearStackScope: [] }>()
const scopedFiles = toRef(props, 'scopedFiles')
const resolvedIndex = toRef(props, 'resolvedIndex')
function selectPath(path: string | null): void { emit('selectedPath', path) }
const scopedPaths = computed(() => scopedFiles.value.map(file => file.path))
const fileTree = useReviewFileTree(scopedPaths)
const { containerRef: fileListRef, visibleItems: visibleRows, range: rowRange, totalHeightPx: fileListHeightPx, onScroll: onFileListScroll } =
  useFixedRowVirtualizer(fileTree.rows, REVIEW_FILE_ROW_HEIGHT_PX, REVIEW_FILE_LIST_OVERSCAN_ROWS)
function fileOfRow(row: ReviewFileTreeRow): ProviderChangedFile | null {
  return row.fileIndex === null ? null : scopedFiles.value[row.fileIndex] ?? null
}
function fileRowTitle(item: ProviderChangedFile): string {
  return item.previousPath && item.previousPath !== item.path
    ? REVIEW_FILE_TREE_COPY.renamedPath(item.path, item.previousPath)
    : item.path
}
function rowTitle(row: ReviewFileTreeRow): string {
  const file = fileOfRow(row)
  return file === null ? row.path : fileRowTitle(file)
}
function rowLabel(row: ReviewFileTreeRow): string {
  return row.kind === 'directory' ? truncateMiddlePath(row.name, REVIEW_FILE_PATH_TRUNCATE_LENGTH) : row.name
}
function rowTrailing(row: ReviewFileTreeRow): string {
  const file = fileOfRow(row)
  return file === null ? REVIEW_FILE_TREE_COPY.directoryCount(row.fileCount) : reviewDiffKindLabel(file.kind)
}
function rowIndent(row: ReviewFileTreeRow): string {
  return `${row.depth * REVIEW_TREE_INDENT_PX}px`
}
function ensureRowVisible(rowIndex: number): void {
  const container = fileListRef.value
  if (container === null || rowIndex < 0) return
  const top = rowIndex * REVIEW_FILE_ROW_HEIGHT_PX
  if (top < container.scrollTop) container.scrollTop = top
  else if (top + REVIEW_FILE_ROW_HEIGHT_PX > container.scrollTop + container.clientHeight) {
    container.scrollTop = top + REVIEW_FILE_ROW_HEIGHT_PX - container.clientHeight
  }
  container.dispatchEvent(new Event('scroll'))
}
function ensureFileVisible(fileIndex: number): void {
  ensureRowVisible(fileTree.rowIndexOfFile(fileIndex))
}
function focusFile(fileIndex: number): void {
  ensureFileVisible(fileIndex)
  void nextTick(() => {
    fileListRef.value?.querySelector<HTMLButtonElement>(`[data-file-index="${fileIndex}"]`)?.focus()
  })
}
const activeRowId = ref<string | null>(null)
const tabbableRowId = computed<string | null>(() => {
  const rows = fileTree.rows.value
  const active = rows.find(row => row.id === activeRowId.value)
  if (active !== undefined) return active.id
  const selected = rows.find(row => row.fileIndex === resolvedIndex.value)
  return selected?.id ?? rows[0]?.id ?? null
})
watch(resolvedIndex, (index) => {
  if (index < 0) return
  ensureFileVisible(index)
  activeRowId.value = fileTree.fileRows.value.find(candidate => candidate.fileIndex === index)?.id ?? null
}, { immediate: true })
function selectFileRow(row: ReviewFileTreeRow | undefined): void {
  if (row === undefined || row.fileIndex === null) return
  const file = fileOfRow(row)
  if (file === null) return
  activeRowId.value = row.id
  selectPath(file.path)
  focusFile(row.fileIndex)
}
function stepFile(delta: number): void {
  const rows = fileTree.fileRows.value
  if (rows.length === 0) return
  const current = rows.findIndex(row => row.fileIndex === resolvedIndex.value)
  selectFileRow(rows[(Math.max(current, 0) + delta + rows.length) % rows.length])
}
defineExpose({ stepFile })
function focusDirectoryRow(row: ReviewFileTreeRow): void {
  activeRowId.value = row.id
  ensureRowVisible(fileTree.rows.value.findIndex(candidate => candidate.id === row.id))
  void nextTick(() => {
    fileListRef.value?.querySelector<HTMLButtonElement>(`[data-row-id="${CSS.escape(row.id)}"]`)?.focus()
  })
}
function toggleDirectoryRow(row: ReviewFileTreeRow): void {
  activeRowId.value = row.id
  fileTree.toggleDirectory(row.id)
  void nextTick(() => fileListRef.value?.dispatchEvent(new Event('scroll')))
}
function activateRow(row: ReviewFileTreeRow): void {
  if (row.kind === 'directory') { toggleDirectoryRow(row); return }
  selectFileRow(row)
}
function moveToRow(row: ReviewFileTreeRow | undefined): void {
  if (row === undefined) return
  if (row.kind === 'file') { selectFileRow(row); return }
  focusDirectoryRow(row)
}
function parentRowIndex(rows: readonly ReviewFileTreeRow[], index: number): number {
  const depth = rows[index]?.depth ?? 0
  for (let cursor = index - 1; cursor >= 0; cursor -= 1) {
    if ((rows[cursor]?.depth ?? 0) < depth) return cursor
  }
  return -1
}
function expandOrDescend(row: ReviewFileTreeRow, index: number, rows: readonly ReviewFileTreeRow[]): void {
  if (fileTree.isCollapsed(row.id)) { toggleDirectoryRow(row); return }
  const child = rows[index + 1]
  if (child !== undefined && child.depth > row.depth) moveToRow(child)
}
function collapseOrAscend(row: ReviewFileTreeRow, index: number, rows: readonly ReviewFileTreeRow[]): void {
  if (row.kind === 'directory' && !fileTree.isCollapsed(row.id)) { toggleDirectoryRow(row); return }
  const parent = parentRowIndex(rows, index)
  if (parent >= 0) moveToRow(rows[parent])
}
function onFileListKeydown(event: KeyboardEvent): void {
  const rows = fileTree.rows.value
  if (rows.length === 0) return
  const index = rows.findIndex(row => row.id === tabbableRowId.value)
  const row = rows[Math.max(index, 0)]
  if (row === undefined) return
  if (event.key === 'ArrowDown') { event.preventDefault(); moveToRow(rows[Math.min(index + 1, rows.length - 1)]) }
  else if (event.key === 'ArrowUp') { event.preventDefault(); moveToRow(rows[Math.max(index - 1, 0)]) }
  else if (event.key === 'ArrowRight') { event.preventDefault(); if (row.kind === 'directory') expandOrDescend(row, index, rows) }
  else if (event.key === 'ArrowLeft') { event.preventDefault(); collapseOrAscend(row, index, rows) }
  else if (event.key === 'Home') { event.preventDefault(); moveToRow(rows[0]) }
  else if (event.key === 'End') { event.preventDefault(); moveToRow(rows[rows.length - 1]) }
  else if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); activateRow(row) }
}

</script>

<template>
      <GcIsland class="diff-file-list">
        <p v-if="filesTruncated" class="diff-file-scope" role="status">
          {{ REVIEW_TAB_COPY.filesTruncatedMarker(expectedFileCount === null || expectedFileCount === undefined
            ? filesTruncated : Math.max(filesTruncated, expectedFileCount - files.length)) }}
        </p>
        <p
          v-if="stackScope"
          class="diff-file-scope"
        >
          <span class="min-w-0 truncate">
            {{ REVIEW_FILE_TREE_COPY.scopeSummary(stackScope.title, scopedFiles.length) }}
          </span>
          <GcButton unstyled
            type="button"
            class="diff-file-scope-clear"
            @click="emit('clearStackScope')"
          >
            {{ REVIEW_FILE_TREE_COPY.clearScope }}
          </GcButton>
        </p>
        <div
          v-if="scopedFiles.length > 0"
          ref="fileListRef"
          role="tree"
          :aria-label="REVIEW_DIFF_COPY.files"
          class="diff-file-scroll"
          tabindex="0"
          @scroll="onFileListScroll"
          @keydown="onFileListKeydown"
        >
          <div
            class="diff-file-track"
            :style="{ height: `${fileListHeightPx}px` }"
          >
            <GcButton unstyled
              v-for="(row, visibleIndex) in visibleRows"
              :key="row.id"
              :data-file-index="row.fileIndex"
              :data-directory-node="row.kind === 'directory' ? row.path : undefined"
              :data-row-id="row.id"
              type="button"
              role="treeitem"
              :aria-level="row.depth + 1"
              :aria-expanded="row.kind === 'directory' ? !fileTree.isCollapsed(row.id) : undefined"
              :aria-selected="row.kind === 'file' ? row.fileIndex === resolvedIndex : undefined"
              :aria-label="row.kind === 'directory' ? REVIEW_FILE_TREE_COPY.toggleDirectory(row.name, fileTree.isCollapsed(row.id)) : undefined"
              :tabindex="row.id === tabbableRowId ? 0 : -1"
              class="diff-file-row flex min-w-0 items-center justify-between gap-gc-8 rounded-gc-6 text-left text-gc-12"
              :class="row.fileIndex === resolvedIndex ? 'bg-elev2 text-ac' : 'text-tx2'"
              :style="{ top: `${(rowRange.first + visibleIndex) * REVIEW_FILE_ROW_HEIGHT_PX}px`, height: `${REVIEW_FILE_ROW_HEIGHT_PX}px`, '--diff-file-indent': rowIndent(row) }"
              :title="rowTitle(row)"
              @click="activateRow(row)"
            >
              <span class="flex min-w-0 items-center gap-gc-4">
                <GcIcon
                  v-if="row.kind === 'directory'"
                  :name="fileTree.isCollapsed(row.id) ? REVIEW_DISCLOSURE_ICONS.collapsed : REVIEW_DISCLOSURE_ICONS.expanded"
                  size="branch"
                />
                <span class="min-w-0 truncate">
                  {{ rowLabel(row) }}
                </span>
              </span>
              <small class="shrink-0 text-tx3">
                {{ rowTrailing(row) }}
              </small>
            </GcButton>
          </div>
        </div>
        <p
          v-if="scopedFiles.length === 0 && (files.length > 0
            || expectedFileCount === 0 && (filesPageError === null || filesPageError === undefined))"
          class="p-gc-12 text-gc-13 text-tx3"
        >
          {{ stackScope && files.length > 0 ? REVIEW_FILE_TREE_COPY.emptyScope : REVIEW_DIFF_COPY.noFiles }}
        </p>
      </GcIsland>
</template>

<style scoped>
.diff-file-list { display: flex; min-height: 0; flex-direction: column; gap: var(--gc-size-2); overflow: hidden; padding: var(--gc-size-6); }
.diff-file-scroll { flex: 1; min-height: 0; overflow-y: auto; }
.diff-file-track { position: relative; width: 100%; }
.diff-file-row {
  position: absolute;
  left: 0;
  width: 100%;
  padding: var(--gc-size-8);
  padding-left: calc(var(--gc-size-8) + var(--diff-file-indent, 0px));
}
.diff-file-row:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-1) * -1); }
.diff-file-row[data-directory-node] { color: var(--gc-tx); font-weight: 600; }
.diff-file-scope {
  display: flex;
  flex: none;
  align-items: center;
  justify-content: space-between;
  gap: var(--gc-size-8);
  border-bottom: var(--gc-size-1) solid var(--gc-bd2);
  padding: var(--gc-size-6) var(--gc-size-8);
  color: var(--gc-tx2);
  font-size: var(--gc-size-11);
}
.diff-file-scope-clear { flex: none; color: var(--gc-ac2); text-decoration: underline; }
.diff-file-list-status { flex: none; padding: var(--gc-size-6) var(--gc-size-8); font-size: var(--gc-size-11); color: var(--gc-tx3); }
.diff-file-list-error { color: var(--gc-red); display: flex; align-items: center; gap: var(--gc-size-8); }
.diff-file-retry { text-decoration: underline; }
</style>
