<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { dismissOidCopyFailure, reportOidCopyFailure } from '@/composables/reportOidCopyFailure'
import GcSubtreeList from '@/components/organisms/GcSubtreeList.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { submoduleCheckoutDetail } from '@/composables/useSubmodules'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import {
  SUBMODULE_CHECKOUT_LABELS,
  SUBMODULE_COPY as copy,
  SUBMODULE_DIRTY_LABELS,
  SUBMODULE_DIRTY_UNKNOWN_LABELS,
  SUBMODULE_HEAD_LABELS,
  SUBMODULE_HEAD_PIN_LABELS,
  SUBMODULE_INDEX_PIN_LABELS,
  SUBMODULE_PRESENCE_LABELS,
  SUBMODULE_REFUSAL_LABELS,
  SUBMODULE_UNINITIALIZED_PRESENCE_KINDS,
  SUBMODULE_URL_SCHEME_LABELS,
} from '@/constants/submodules'
import type { IpcError, SubmoduleEntry, SubmoduleInspection, SubmoduleIssue, SubtreeEntry } from '@/types/generated/bindings'

const props = defineProps<{
  path: string
  entry: SubmoduleEntry | null
  inspection: SubmoduleInspection | null
  state: SubmoduleLoadState
  error: IpcError | null
  issues: SubmoduleIssue[]
  openable: boolean
  subtrees: SubtreeEntry[]
  subtreeComplete?: boolean
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  repoPath?: string | null
  isSubtreePullPending: (prefix: string) => boolean
  actionPending: boolean
}>()
const emit = defineEmits<{
  close: []; retry: []; open: [workdirPath: string]
  init: []; syncUrl: []; update: []; remove: []
  pullSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
}>()
const entry = computed(() => props.inspection?.entry ?? props.entry)
const checkout = computed(() => props.inspection === null ? null : props.inspection.checkout)
const available = computed(() => props.inspection === null ? null : submoduleCheckoutDetail(props.inspection.checkout))
const dirty = computed(() => available.value?.dirty ?? null)
const backgroundTasks = useBackgroundTasksStore()
const dirtyUnknown = computed(() => dirty.value?.kind === 'unknown' ? SUBMODULE_DIRTY_UNKNOWN_LABELS[dirty.value.reason] : null)
const refusal = computed(() => {
  const presence = entry.value?.presence
  if (presence?.kind === 'refused') return SUBMODULE_REFUSAL_LABELS[presence.reason]
  const state = checkout.value
  return state?.kind === 'refused' ? SUBMODULE_REFUSAL_LABELS[state.reason] : null
})
backgroundTasks.observeNotices(() => dirtyUnknown.value, reason => reason ? [{
  kind: 'warning', start: { kind: 'component-progress', repoPath: props.repoPath ?? null,
    subject: copy.inspector, identityKey: `${props.path}:dirty` }, message: reason,
}] : [], { immediate: true })
backgroundTasks.observeNotices(() => refusal.value, reason => reason ? [{
  kind: 'warning', start: { kind: 'component-progress', repoPath: props.repoPath ?? null,
    subject: copy.inspector, identityKey: `${props.path}:refusal` }, message: reason,
}] : [], { immediate: true })
const matchLabel = (value: boolean | null): string => value === null ? copy.unknownMatch : value ? copy.matches : copy.differs
const isUninitialized = computed(() => entry.value !== null && SUBMODULE_UNINITIALIZED_PRESENCE_KINDS.has(entry.value.presence.kind))
const removeConfirmation = ref<{ path: string; repoPath: string | null | undefined } | null>(null)

watch([() => props.path, () => props.repoPath], cancelRemove)
backgroundTasks.observeNotices(() => {
  const value = dirty.value
  return value?.kind === 'dirty' && value.truncated
}, truncated => truncated ? [{
  kind: 'warning', start: { kind: 'component-progress', repoPath: props.repoPath ?? null,
    subject: copy.dirtyTruncated, identityKey: props.path }, message: copy.dirtyTruncated,
}] : [], { immediate: true })

function requestRemove(): void {
  removeConfirmation.value = { path: props.path, repoPath: props.repoPath }
  backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repoPath ?? null,
    subject: copy.removeConfirmWarning, identityKey: props.path }, copy.removeConfirmWarning)
}

function cancelRemove(): void {
  removeConfirmation.value = null
}

function confirmRemove(): void {
  const confirmation = removeConfirmation.value
  cancelRemove()
  if (confirmation === null || confirmation.path !== props.path || confirmation.repoPath !== props.repoPath) return
  emit('remove')
}
</script>

<template>
  <section data-ui="submodule-inspector" :aria-label="copy.inspector" :aria-busy="state === 'loading'" class="flex min-h-0 flex-col gap-gc-8 p-gc-12 text-gc-11 text-tx2">
    <header class="flex items-start gap-gc-6">
      <div class="min-w-0 flex-1">
        <b data-ui="submodule-inspector.path" class="block overflow-wrap-anywhere text-gc-12 text-tx">{{ path }}</b>
        <p v-if="entry?.metadata.kind === 'configured'" data-ui="submodule-inspector.name" class="text-tx3">{{ copy.declaredAs }}: {{ entry.metadata.name }}</p>
        <p v-else data-ui="submodule-inspector.undeclared" class="text-tx3">{{ copy.undeclared }}</p>
      </div>
      <GcButton size="iconSmall" variant="mutedIcon" type="button" data-ui="submodule-inspector.close" :aria-label="copy.close" @click="emit('close')"><GcIcon name="x" aria-hidden="true" /></GcButton>
    </header>

    <div v-if="error"><GcButton size="text" variant="link" type="button" data-ui="submodule-inspector.retry"  @click="emit('retry')">{{ copy.retry }}</GcButton></div>

    <dl v-if="entry" data-ui="submodule-inspector.entry" class="grid grid-cols-[max-content_1fr] gap-x-gc-8 gap-y-gc-4">
      <dt class="text-tx3">{{ copy.url }}</dt>
      <dd v-if="entry.metadata.kind === 'configured' && entry.metadata.url" data-ui="submodule-inspector.url" class="min-w-0">
        <span class="overflow-wrap-anywhere">{{ entry.metadata.url.display }}</span>
        <span class="text-tx3"> · {{ SUBMODULE_URL_SCHEME_LABELS[entry.metadata.url.scheme] }}</span>
        <span v-if="entry.metadata.url.redacted" data-ui="submodule-inspector.url-redacted" class="text-tx3"> · {{ copy.urlRedacted }}</span>
      </dd>
      <dd v-else data-ui="submodule-inspector.url-absent" class="text-tx3">{{ copy.urlAbsent }}</dd>

      <dt class="text-tx3">
        <GcTooltip v-slot="{ describedBy }" :text="copy.headPinHelp">
          <span tabindex="0" data-ui="submodule-inspector.head-pin-help" :aria-describedby="describedBy" class="cursor-help underline decoration-dotted underline-offset-2">{{ copy.headPin }}</span>
        </GcTooltip>
      </dt>
      <dd data-ui="submodule-inspector.head-pin" class="flex min-w-0 flex-wrap items-center gap-gc-4">
        <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="entry.headPin.kind === 'pinned'" :oid="entry.headPin.oid" />
        <span v-else>{{ SUBMODULE_HEAD_PIN_LABELS[entry.headPin.kind] }}</span>
      </dd>

      <dt class="text-tx3">
        <GcTooltip v-slot="{ describedBy }" :text="copy.indexPinHelp">
          <span tabindex="0" data-ui="submodule-inspector.index-pin-help" :aria-describedby="describedBy" class="cursor-help underline decoration-dotted underline-offset-2">{{ copy.indexPin }}</span>
        </GcTooltip>
      </dt>
      <dd data-ui="submodule-inspector.index-pin" class="flex min-w-0 flex-wrap items-center gap-gc-4">
        <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="entry.indexPin.kind === 'staged'" :oid="entry.indexPin.oid" />
        <span v-else>{{ SUBMODULE_INDEX_PIN_LABELS[entry.indexPin.kind] }}</span>
      </dd>

      <template v-if="entry.indexPin.kind === 'conflicted'">
        <dt class="text-tx3">{{ copy.conflictBase }}</dt>
        <dd data-ui="submodule-inspector.conflict-base">
          <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="entry.indexPin.base" :oid="entry.indexPin.base" />
          <span v-else class="text-tx3">{{ copy.conflictStageAbsent }}</span>
        </dd>
        <dt class="text-tx3">{{ copy.conflictOurs }}</dt>
        <dd data-ui="submodule-inspector.conflict-ours">
          <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="entry.indexPin.ours" :oid="entry.indexPin.ours" />
          <span v-else class="text-tx3">{{ copy.conflictStageAbsent }}</span>
        </dd>
        <dt class="text-tx3">{{ copy.conflictTheirs }}</dt>
        <dd data-ui="submodule-inspector.conflict-theirs">
          <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="entry.indexPin.theirs" :oid="entry.indexPin.theirs" />
          <span v-else class="text-tx3">{{ copy.conflictStageAbsent }}</span>
        </dd>
      </template>

      <dt class="text-tx3">{{ copy.presence }}</dt>
      <dd data-ui="submodule-inspector.presence">
        {{ entry.presence.kind === 'refused' ? '' : SUBMODULE_PRESENCE_LABELS[entry.presence.kind] }}
      </dd>

      <template v-if="checkout">
        <dt class="text-tx3">{{ copy.checkout }}</dt>
        <dd data-ui="submodule-inspector.checkout">
          {{ SUBMODULE_CHECKOUT_LABELS[checkout.kind] }}
        </dd>
      </template>

      <template v-if="available">
        <dt class="text-tx3">{{ copy.workdir }}</dt>
        <dd data-ui="submodule-inspector.workdir" class="overflow-wrap-anywhere">{{ available.workdirPath }}</dd>

        <dt class="text-tx3">{{ copy.childHead }}</dt>
        <dd data-ui="submodule-inspector.child-head" class="flex min-w-0 flex-wrap items-center gap-gc-4">
          <GcTooltip v-if="available.head.kind === 'detached'" v-slot="{ describedBy }" :text="copy.detachedHelp">
            <span tabindex="0" data-ui="submodule-inspector.detached-help" :aria-describedby="describedBy" class="cursor-help underline decoration-dotted underline-offset-2">{{ SUBMODULE_HEAD_LABELS[available.head.kind] }}</span>
          </GcTooltip>
          <span v-else>{{ SUBMODULE_HEAD_LABELS[available.head.kind] }}</span>
          <span v-if="available.head.kind === 'branch'" data-ui="submodule-inspector.child-branch" class="truncate text-tx">{{ available.head.name }}</span>
          <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="available.head.kind !== 'unborn'" :oid="available.head.oid" />
        </dd>

        <dt class="text-tx3">{{ copy.matchesHeadPin }}</dt>
        <dd data-ui="submodule-inspector.matches-head">{{ matchLabel(available.matchesHeadPin) }}</dd>

        <dt class="text-tx3">{{ copy.matchesIndexPin }}</dt>
        <dd data-ui="submodule-inspector.matches-index">{{ matchLabel(available.matchesIndexPin) }}</dd>

        <dt class="text-tx3">{{ copy.dirty }}</dt>
        <dd v-if="dirty" data-ui="submodule-inspector.dirty">
          {{ SUBMODULE_DIRTY_LABELS[dirty.kind] }}
          <span v-if="dirty.kind === 'dirty'" data-ui="submodule-inspector.dirty-counts" class="block text-tx3">
            {{ copy.modified(dirty.modified) }} · {{ copy.staged(dirty.staged) }} · {{ copy.untracked(dirty.untracked) }}
          </span>
        </dd>
      </template>
    </dl>

    <GcEmptyState v-else-if="state !== 'loading' && !error" data-ui="submodule-inspector.unknown" layout="stage" icon="folder" :line="copy.noSelection" />


    <section v-if="entry" data-ui="submodule-inspector.actions" class="flex flex-col gap-gc-4">
      <div class="flex flex-wrap gap-gc-4">
        <GcButton v-if="isUninitialized" data-ui="submodule-inspector.action-init" :disabled="actionPending" @click="emit('init')">{{ copy.initSubmodule }}</GcButton>
        <GcButton data-ui="submodule-inspector.action-sync-url" :disabled="actionPending" @click="emit('syncUrl')">{{ copy.syncUrlSubmodule }}</GcButton>
        <GcButton data-ui="submodule-inspector.action-update" :disabled="actionPending" @click="emit('update')">{{ copy.updateSubmodule }}</GcButton>
        <GcButton data-ui="submodule-inspector.action-remove" :disabled="actionPending" @click="requestRemove">{{ copy.removeSubmodule }}</GcButton>
      </div>
    </section>

    <section data-ui="submodule-inspector.subtrees" :aria-label="copy.subtreesHeading" class="flex flex-col gap-gc-4">
      <GcSectionHeader variant="eyebrow" as="h3" :title="copy.subtreesHeading" />
      <GcSubtreeList
        namespace="submodule-inspector"
        :subtrees="subtrees"
        :subtree-complete="subtreeComplete"
        :subtree-state="subtreeState"
        :subtree-error="subtreeError"
        :repo-path="repoPath"
        :is-pull-pending="isSubtreePullPending"
        @pull="(...args) => emit('pullSubtree', ...args)"
     />
    </section>

    <footer class="flex flex-col gap-gc-4">
      <GcButton size="sm"
        v-if="available"
        type="button"
        data-ui="submodule-inspector.open"
        :disabled="!openable"
        class="w-full"
        @click="emit('open', available.workdirPath)"
      ><span class="inline-flex items-center gap-gc-4">{{ copy.open }}<GcIcon name="externalLink" aria-hidden="true" size="utility" /></span></GcButton>
      <small data-ui="submodule-inspector.notice" class="text-tx3">{{ copy.inspecting }}</small>
    </footer>

    <GcModal v-if="removeConfirmation !== null" open role="alertdialog" :title="copy.removeConfirmTitle" @close="cancelRemove">
      <p data-ui="submodule-inspector.remove-confirm-body" class="text-gc-13 text-tx">{{ copy.removeConfirmBody(path) }}</p>
      <template #actions>
        <GcButton autofocus data-ui="submodule-inspector.remove-confirm-cancel" @click="cancelRemove">{{ copy.removeConfirmCancel }}</GcButton>
        <GcButton variant="primary" data-ui="submodule-inspector.remove-confirm-confirm" @click="confirmRemove">{{ copy.removeConfirmConfirm }}</GcButton>
      </template>
    </GcModal>
  </section>
</template>

<style scoped>
.overflow-wrap-anywhere { overflow-wrap: anywhere; }
</style>
