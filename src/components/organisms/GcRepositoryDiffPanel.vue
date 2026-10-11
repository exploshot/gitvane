<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, nextTick, ref, toRef, useId, watch } from 'vue'

import GcDependencyDiffInsights from '@/components/molecules/GcDependencyDiffInsights.vue'
import GcDiffComparisonLabels from '@/components/molecules/GcDiffComparisonLabels.vue'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { useDiffContext } from '@/composables/useDiffContext'
import { useWorkingFileEditor } from '@/composables/useWorkingFileEditor'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { applyTextareaEdit } from '@/composables/sourceEditText'
import { DIFF_CONTEXT_COPY, expandedContextLines } from '@/constants/diffContext'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { DIFF_COPY } from '@/constants/diff'
import { SOURCE_EDIT, SOURCE_EDIT_COPY, SOURCE_UNAVAILABLE_COPY } from '@/constants/sourceEdit'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { SaveWorkingFile } from '@/composables/useWorkingFileEditor'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffFile, DiffHunk, DiffTarget, HunkSelection, IpcError, WorkingFileVersion } from '@/types/generated/bindings'

const props = defineProps<{ file?: DiffFile; path: string; loading?: boolean; hydrationStatus?: { state: boolean; error: string | null }; error?: IpcError | null; comparison: string; focused: boolean; contextKey?: string; repoPath?: string | null; target?: DiffTarget | null; selectable?: boolean; selectionDisabled?: boolean; editable?: boolean; editPending?: boolean; save?: SaveWorkingFile }>()
const dependencyContext = computed<DependencyDiffContext | null>(() => {
  const target = props.target === undefined ? props.file?.context?.target : props.target
  if (target?.kind !== 'treeToTree' && target?.kind !== 'emptyTreeToTree') return null
  return {
    repoPath: props.repoPath ?? null, reviewTabId: null, headRevision: target.newSha,
    baseRevision: target.kind === 'treeToTree' ? target.oldSha : null,
    path: props.path, hunks: props.file?.hunks ?? [], expandedLines: expandedContextLines(gaps.value),
    surface: 'history',
  }
})
const diffContextKey = computed(() => JSON.stringify([props.contextKey ?? props.comparison, props.path]))
const emit = defineEmits<{ close: []; focus: []; retry: [] }>()
const mode = ref<DiffMode>('unified')
const context = useDiffContext(toRef(props, 'file'), computed(() => props.repoPath ?? null))
const { gaps, hasExpanded, unavailableReason } = context
defineSlots<{ actions(props: { hunk: DiffHunk; selection: HunkSelection | null; selectedCount: number }): unknown }>()

const editorId = useId()
const editorRef = ref<HTMLTextAreaElement | null>(null)
const editButtonRef = ref<HTMLButtonElement | null>(null)
const editableFile = computed<boolean>(previous => props.file === undefined
  ? previous === true : !props.file.binary)
const canEdit = computed(() => props.editable === true && props.save !== undefined && editableFile.value)

async function persist(path: string, content: string, version: WorkingFileVersion): Promise<IpcError | null> {
  const handler = props.save
  if (handler === undefined) return { code: 'validation', message: SOURCE_EDIT_COPY.failed }
  return handler(path, content, version)
}

const editor = useWorkingFileEditor(
  computed(() => props.repoPath ?? null),
  computed(() => props.path),
  canEdit,
  persist,
)
watch(() => props.contextKey ?? props.comparison, () => editor.detach(), { flush: 'sync' })
const { phase: editorPhase, content: editorContent, error: editorError, dirty, busy, stale } = editor
useBackgroundStatusTask({ kind: 'component-progress',
  status: () => ({ state: editorPhase.value === 'loading', error: editorError.value }),
  repoPath: () => props.repoPath ?? null, subject: () => SOURCE_EDIT_COPY.loading,
  identityKey: () => props.path })
useBackgroundStatusTask({ kind: 'component-progress',
  status: () => props.hydrationStatus ?? { state: false, error: null },
  repoPath: () => props.repoPath ?? null, subject: () => DIFF_COPY.loadingFile,
  identityKey: () => diffContextKey.value })
const textareaContent = computed(() => editorContent.value.replace(/\r\n?/g, '\n'))
const editorBlocked = computed(() => busy.value || props.file === undefined || props.editPending === true || props.loading === true || props.error != null)
const inputBlocked = computed(() => busy.value || props.editPending === true && props.loading !== true)
const editorTitle = computed(() => props.file?.binary ? SOURCE_UNAVAILABLE_COPY.binary : SOURCE_EDIT_COPY.edit)
const stagingReady = computed(() => props.selectable === true && props.selectionDisabled !== true
  && props.loading !== true && props.error == null && props.file !== undefined && !props.file.binary
  && props.file.hunks.some(hunk => hunk.selection != null) ? props.target?.kind : undefined)

watch(editorPhase, (next, previous) => {
  if (previous === next) return
  void nextTick(() => {
    if (next === 'editing' && previous === 'loading') editorRef.value?.focus()
    if (next === 'closed') editButtonRef.value?.focus()
  })
})

function onInput(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLTextAreaElement)) return
  editor.update(applyTextareaEdit(editorContent.value, target.value))
  if (editorError.value === SOURCE_EDIT_COPY.tooLarge) target.value = textareaContent.value
}
</script>

<template>
  <GcMessageRelay v-if="editorError && editorError !== SOURCE_EDIT_COPY.tooLarge" :message="editorError" />
  <section
    class="repo-diff"
    data-ui="repo.diff"
    :aria-label="path"
    :aria-busy="loading === true"
    :data-staging-ready="stagingReady"
  >
    <header>
      <button
        data-ui="repo.diff.close"
        :aria-label="copy.closeDiff"
        @click="emit('close')"
      >
        <GcIcon
          name="x"
          aria-hidden="true"
        />
      </button>
      <span
        class="path"
        :title="path"
      >
        {{ path }}
      </span>
      <button
        :aria-pressed="mode === 'unified'"
        @click="mode = 'unified'"
      >
        {{ copy.unified }}
      </button>
      <button
        :aria-pressed="mode === 'split'"
        @click="mode = 'split'"
      >
        {{ copy.split }}
      </button>
    </header>
    <div class="comparison">
      <span>
        {{ comparison }}
      </span>
      <div class="diff-actions">
        <span
          v-if="editable !== true"
          class="read-only"
          data-ui="repo.diff.read-only"
          :title="SOURCE_EDIT_COPY.readOnlyReason"
        >
          {{ SOURCE_EDIT_COPY.readOnly }}
        </span>
        <button
          v-else
          ref="editButtonRef"
          data-ui="repo.diff.edit"
          :disabled="!canEdit || editorBlocked || editorPhase !== 'closed'"
          :title="editorTitle"
          @click="editor.openEditor"
        >
          {{ SOURCE_EDIT_COPY.edit }}
        </button>
        <GcTooltip
          v-if="hasExpanded"
          v-slot="{ describedBy }"
          :text="DIFF_CONTEXT_COPY.less"
        >
          <button
            data-ui="repo.diff.less-context"
            :aria-describedby="describedBy"
            @click="context.showLessAll"
          >
            {{ DIFF_CONTEXT_COPY.less }}
          </button>
        </GcTooltip>
        <button @click="emit('focus')">
          {{ focused ? copy.restoreDiff : copy.focusDiff }}
        </button>
      </div>
    </div>
    <p
      v-if="!loading && !error && unavailableReason"
      class="context-unavailable"
    >
      {{ unavailableReason }}
    </p>
    <GcDiffComparisonLabels v-if="mode === 'split' && editorPhase === 'closed'" :target="target ?? file?.context?.target ?? null" />
    <section
      v-if="editorPhase !== 'closed'"
      class="source-edit"
      data-ui="repo.diff.editor"
      :aria-label="SOURCE_EDIT_COPY.label"
    >
      <label
        class="editor-label"
        :for="editorId"
      >
        {{ SOURCE_EDIT_COPY.label }} — {{ path }}
      </label>
      <div v-if="loading" />
      <p
        v-else-if="error"
        data-ui="repo.diff.error"
        class="editor-error"
        role="alert"
      >
        {{ error.message }}
        <button type="button" data-ui="repo.diff.retry" class="ml-gc-8 underline" @click="emit('retry')">{{ copy.retry }}</button>
      </p>
      <p
        v-if="editorError === SOURCE_EDIT_COPY.tooLarge"
        class="editor-error"
        role="alert"
        data-ui="repo.diff.editor-error"
      >
        {{ editorError }}
      </p>
      <textarea
        v-if="editorPhase !== 'unavailable' && editorPhase !== 'loading'"
        :id="editorId"
        ref="editorRef"
        data-ui="repo.diff.editor-input"
        :rows="SOURCE_EDIT.editorRows"
        :value="textareaContent"
        :disabled="inputBlocked"
        :readonly="loading === true || error != null"
        :aria-busy="editorBlocked"
        spellcheck="false"
        @input="onInput"
      />
      <div class="editor-actions">
        <span
          v-if="dirty"
          class="editor-note"
          data-ui="repo.diff.editor-dirty"
        >
          {{ SOURCE_EDIT_COPY.dirty }}
        </span>
        <span
          v-if="editorPhase === 'saving'"
          class="editor-note"
        >
          {{ SOURCE_EDIT_COPY.saving }}
        </span>
        <button
          v-if="stale"
          data-ui="repo.diff.editor-reload"
          :disabled="editorBlocked"
          :title="SOURCE_EDIT_COPY.reloadReason"
          @click="editor.reload"
        >
          {{ SOURCE_EDIT_COPY.reload }}
        </button>
        <button
          v-if="editorPhase !== 'unavailable'"
          data-ui="repo.diff.editor-save"
          :disabled="editorBlocked || !dirty"
          @click="editor.submit"
        >
          {{ SOURCE_EDIT_COPY.save }}
        </button>
        <button
          data-ui="repo.diff.editor-cancel"
          :disabled="editorPhase === 'saving'"
          @click="editorPhase === 'unavailable' ? editor.dismiss() : editor.cancelEditor()"
        >
          {{ SOURCE_EDIT_COPY.cancel }}
        </button>
      </div>
    </section>
    <div
      v-else-if="error || file === undefined"
      class="code-scroll"
    >
      <div v-if="loading" />
      <p
        v-else-if="error"
        data-ui="repo.diff.error"
        class="p-gc-12 text-red"
        role="alert"
      >
        {{ error.message }}
        <button type="button" data-ui="repo.diff.retry" class="ml-gc-8 underline" @click="emit('retry')">{{ copy.retry }}</button>
      </p>
      <p
        v-else
        class="p-gc-12 text-tx3"
      >
        {{ DIFF_COPY.empty }}
      </p>
    </div>
    <div
      v-else
      class="code-scroll"
    >
      <p
        v-if="file.binary"
        class="p-gc-12 text-tx3"
      >
        {{ DIFF_COPY.binary }}
      </p>
      <p
        v-else-if="file.hunks.length === 0"
        class="p-gc-12 text-tx3"
      >
        {{ DIFF_COPY.noHunks }}
      </p>
      <GcDependencyDiffInsights
        v-else-if="dependencyContext !== null && repoPath"
        :context="dependencyContext"
      >
        <template #default="{ decorations, interact }">
          <GcVirtualDiff
            :key="path"
            :file-path="path"
            :decorations="decorations"
            :hunks="file.hunks"
            :mode="mode"
            :context-key="diffContextKey"
            :gaps="gaps"
            :selectable="selectable"
            :selection-disabled="selectionDisabled || loading || error != null"
            @dependency-interaction="interact"
            @expand-context="context.expand"
            @less-context="context.showLess"
          >
            <template #actions="{ hunk, selection, selectedCount }">
              <slot
                v-if="!loading && !error"
                name="actions"
                :hunk="hunk"
                :selection="selection"
                :selected-count="selectedCount"
              />
            </template>
          </GcVirtualDiff>
        </template>
      </GcDependencyDiffInsights>
      <GcVirtualDiff
        v-else
        :key="path"
        :file-path="path"
        :hunks="file.hunks"
        :mode="mode"
        :context-key="diffContextKey"
        :gaps="gaps"
        :selectable="selectable"
        :selection-disabled="selectionDisabled || loading || error != null"
        @expand-context="context.expand"
        @less-context="context.showLess"
      >
        <template #actions="{ hunk, selection, selectedCount }">
          <slot
            v-if="!loading && !error"
            name="actions"
            :hunk="hunk"
            :selection="selection"
            :selected-count="selectedCount"
          />
        </template>
      </GcVirtualDiff>
    </div>
  </section>
</template>

<style scoped>
.repo-diff { position: relative; min-width: 0; display: flex; flex-direction: column; min-height: 0; height: 100%; background: var(--gc-bg); font-size: var(--gc-size-12); }
header, .comparison { flex: none; display: flex; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-5) var(--gc-size-10); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
header { background: var(--gc-elev2); }
button { padding: var(--gc-size-3) var(--gc-size-7); border-radius: var(--gc-size-3); white-space: nowrap; }
button:hover, button[aria-pressed=true] { background: var(--gc-acbg); }
.path { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: monospace; }
.comparison { color: var(--gc-tx2); font-size: var(--gc-size-11); justify-content: space-between; }
.comparison span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.context-unavailable { flex: none; padding: var(--gc-size-4) var(--gc-size-10); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.diff-actions { display: flex; align-items: center; flex: none; gap: var(--gc-size-8); }
.read-only { color: var(--gc-tx3); font-size: var(--gc-size-11); white-space: nowrap; }
.code-scroll { display: flex; flex-direction: column; min-width: 0; min-height: 0; flex: 1; overflow: hidden; }
.source-edit { display: flex; flex-direction: column; gap: var(--gc-size-5); min-height: 0; flex: 1; padding: var(--gc-size-8) var(--gc-size-10); }
.editor-label { color: var(--gc-tx2); font-size: var(--gc-size-11); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.editor-error { color: var(--gc-danger, var(--gc-tx1)); font-size: var(--gc-size-11); }
.editor-note { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.source-edit textarea { flex: 1; min-height: 0; width: 100%; resize: none; font-family: monospace; font-size: var(--gc-size-12); background: var(--gc-elev1); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-3); padding: var(--gc-size-6); }
.editor-actions { display: flex; align-items: center; gap: var(--gc-size-8); flex: none; }
.editor-actions button:disabled { opacity: 0.5; }
</style>
