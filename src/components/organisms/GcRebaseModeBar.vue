<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick, onMounted, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { REBASE_COPY } from '@/constants/rebase'
import { REBASE_MODE_ICON, REPOSITORY_HEADER_COPY as copy } from '@/constants/repositoryHeader'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'

const repository = useRepositoryStore()
const { repoPath, loadState } = storeToRefs(repository)
const { activeTabId } = storeToRefs(useWorkspaceStore())
const rebase = useRebaseStore()
const modes = useRepositoryModes()
const root = ref<HTMLElement | null>(null)
const session = computed(() => repoPath.value === null ? null : rebase.sessionFor(repoPath.value))
const replacement = computed(() => session.value?.replacement ?? null)
const summary = computed(() => {
  const current = session.value
  if (current?.execution?.pause) return REBASE_COPY.paused
  const plan = current?.plan ?? null
  return plan === null ? copy.rebaseDraft : copy.rebaseSummary(plan.steps.length, plan.upstreamOid.slice(0, DETAIL_SHA_LENGTH))
})
const applicable = computed(() => {
  const current = session.value
  return current !== null && current.replacement === null && loadState.value === 'ready' && !current.busy && current.execution === null
    && !current.executionFailed && current.recoveryState !== 'loading' && (current.plan?.steps.length ?? 0) > 0
})

function apply(): void {
  if (repoPath.value !== null && applicable.value) void rebase.executePlan(repoPath.value, activeTabId.value)
}
const replaceable = computed(() => repoPath.value !== null && replacement.value !== null && rebase.canReplaceDraft(repoPath.value))

function focusBar(): void {
  void nextTick(() => root.value?.focus())
}
function replaceDraft(): void {
  if (repoPath.value === null || !replaceable.value) return
  void rebase.replaceDraft(repoPath.value)
  focusBar()
}
function keepDraft(): void {
  if (repoPath.value === null) return
  rebase.keepDraft(repoPath.value)
  focusBar()
}

onMounted(() => {
  const focused = document.activeElement
  if (focused === null || focused === document.body || !focused.isConnected) root.value?.focus()
})
</script>

<template>
  <div ref="root" role="region" tabindex="-1" :aria-label="copy.rebaseMode" data-ui="repo.mode" class="rebase-mode">
    <GcIcon :name="REBASE_MODE_ICON" size="status" class="mode-icon" />
    <strong>{{ copy.rebaseMode }}</strong>
    <span aria-hidden="true" class="mode-dot">·</span>
    <template v-if="replacement !== null">
      <span role="alert" data-ui="repo.mode.replace-prompt" class="mode-summary">{{ copy.replaceDraft(replacement.upstreamOid.slice(0, DETAIL_SHA_LENGTH)) }}</span>
      <GcButton size="row" data-ui="repo.mode.keep-draft" @click="keepDraft">{{ copy.keepDraft }}</GcButton>
      <GcButton size="row" variant="primary" data-ui="repo.mode.replace-draft" :disabled="!replaceable" @click="replaceDraft">{{ copy.replace }}</GcButton>
    </template>
    <template v-else>
      <span data-ui="repo.mode.summary" class="mode-summary">{{ summary }}</span>
      <GcButton size="row" data-ui="repo.mode.cancel" :disabled="session?.busy === true" @click="modes.leaveInteractiveRebase()">{{ copy.cancel }}</GcButton>
      <GcButton size="row" variant="primary" data-ui="repo.mode.apply" :disabled="!applicable" @click="apply">{{ copy.apply }}</GcButton>
    </template>
  </div>
</template>

<style scoped>
.rebase-mode { display: flex; flex: 0 1 auto; align-items: center; gap: var(--gc-size-8); height: var(--gc-size-28); min-width: 0; padding: 0 var(--gc-size-4) 0 var(--gc-size-10); border: var(--gc-size-1) solid var(--gc-ac); border-radius: var(--gc-size-6); background: var(--gc-acbg); font-size: var(--gc-size-11); white-space: nowrap; }
.rebase-mode:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.rebase-mode strong { color: var(--gc-ac2); font-weight: 600; }
.rebase-mode button:disabled { opacity: .5; }
.mode-icon { color: var(--gc-ac2); }
.mode-dot, .mode-summary { color: var(--gc-tx2); }
.mode-summary { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
</style>
