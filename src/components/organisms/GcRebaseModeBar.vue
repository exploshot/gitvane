<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { REPOSITORY_HEADER_COPY as copy } from '@/constants/repositoryHeader'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'

const repository = useRepositoryStore()
const { repoPath, loadState } = storeToRefs(repository)
const { activeTabId } = storeToRefs(useWorkspaceStore())
const rebase = useRebaseStore()
const modes = useRepositoryModes()
const session = computed(() => repoPath.value === null ? null : rebase.sessionFor(repoPath.value))
const summary = computed(() => {
  const plan = session.value?.plan ?? null
  return plan === null ? copy.rebaseDraft : copy.rebaseSummary(plan.steps.length, plan.upstreamOid.slice(0, DETAIL_SHA_LENGTH))
})
const applicable = computed(() => {
  const current = session.value
  return current !== null && loadState.value === 'ready' && !current.busy && current.execution === null && !current.executionFailed
    && current.recoveryState !== 'loading' && (current.plan?.steps.length ?? 0) > 0
})

function apply(): void {
  if (repoPath.value !== null && applicable.value) void rebase.executePlan(repoPath.value, activeTabId.value)
}
</script>

<template>
  <div role="region" :aria-label="copy.rebaseMode" data-ui="repo.mode" class="rebase-mode">
    <GcIcon name="branch" size="status" class="mode-icon" />
    <strong>{{ copy.rebaseMode }}</strong>
    <span aria-hidden="true" class="mode-dot">·</span>
    <span data-ui="repo.mode.summary" class="mode-summary">{{ summary }}</span>
    <GcButton size="row" data-ui="repo.mode.cancel" :disabled="session?.busy === true" @click="modes.leaveInteractiveRebase()">{{ copy.cancel }}</GcButton>
    <GcButton size="row" variant="primary" data-ui="repo.mode.apply" :disabled="!applicable" @click="apply">{{ copy.apply }}</GcButton>
  </div>
</template>

<style scoped>
.rebase-mode { display: flex; flex: 0 1 auto; align-items: center; gap: var(--gc-size-8); height: var(--gc-size-28); min-width: 0; padding: 0 var(--gc-size-4) 0 var(--gc-size-10); border: var(--gc-size-1) solid var(--gc-ac); border-radius: var(--gc-size-6); background: var(--gc-acbg); font-size: var(--gc-size-11); white-space: nowrap; }
.rebase-mode strong { color: var(--gc-ac2); font-weight: 600; }
.mode-icon { color: var(--gc-ac2); }
.mode-dot, .mode-summary { color: var(--gc-tx2); }
.mode-summary { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
</style>
