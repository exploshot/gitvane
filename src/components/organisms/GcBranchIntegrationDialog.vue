<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { ref, useId, watch } from 'vue'

import GcModal from '@/components/atoms/GcModal.vue'
import { BRANCH_INTEGRATION_COPY as copy, BRANCH_INTEGRATION_OPERATIONS, branchIntegrationReason } from '@/constants/branchIntegration'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import type { BranchIntegrationOperation } from '@/types/generated/bindings'

const emit = defineEmits<{ inspectConflicts: [path: string, sourceWorktreePath: string | null] }>()
const integration = useBranchIntegrationStore()
const selected = ref<BranchIntegrationOperation>('merge')
const operationGroupName = `branch-integration-operation-${useId()}`
watch(() => integration.choice, () => {
  selected.value = integration.selectedOperation ?? 'merge'
  if (reason(selected.value) !== null) {
    const available = BRANCH_INTEGRATION_OPERATIONS.find(operation => reason(operation) === null)
    if (available !== undefined) selected.value = available
  }
})

function label(operation: BranchIntegrationOperation): string {
  if (operation === 'fastForward') return copy.fastForward
  if (operation === 'rebase') return copy.rebase
  return copy.merge
}

function reason(operation: BranchIntegrationOperation): string | null {
  const choice = integration.choice
  if (choice === null) return null
  const candidate = choice.candidate
  if (operation === 'rebase') return candidate.rebaseReason === null ? null : branchIntegrationReason(candidate.rebaseReason)
  if (candidate.blockedReason !== null) return branchIntegrationReason(candidate.blockedReason)
  if (operation === 'fastForward' && !candidate.fastForward) return copy.fastForwardUnavailable(choice.preview.sourceRef, candidate.targetRef)
  return null
}

function close(): void {
  if (integration.pending) return
  if (integration.choice !== null) integration.cancel()
  integration.dismiss()
}
</script>

<template>
  <GcModal :open="(integration.choice !== null && integration.showMenu) || integration.outcome !== null || (integration.error !== null && integration.mergeRequest === null && integration.rebaseRequest === null)" :title="integration.choice === null
    ? copy.resultTitle
    : copy.title(selected, integration.choice.preview.sourceRef, integration.choice.candidate.targetRef)" @close="close">
    <template v-if="integration.choice !== null">
      <p data-integration-commits>{{ copy.moved(integration.choice.candidate.sourceCommitCount) }}</p>
      <ul data-integration-moved-commits class="mt-gc-8 max-h-gc-150 overflow-y-auto font-mono text-gc-11">
        <li v-for="oid in integration.movedCommitIds" :key="oid">{{ oid }}</li>
      </ul>
      <button v-if="integration.movedCommitIds.length < integration.movedCommitCount" type="button" class="gc-settings-button mt-gc-8"
        data-integration-more-commits :disabled="integration.loadingCommits" @click="integration.loadMoreCommits()">
        {{ integration.loadingCommits ? copy.loadingCommits : copy.loadMoreCommits }}
        {{ copy.moreCommits(integration.movedCommitCount - integration.movedCommitIds.length) }}
      </button>
      <div class="mt-gc-8 flex flex-col gap-gc-6" role="radiogroup" :aria-label="copy.title(selected, integration.choice.preview.sourceRef, integration.choice.candidate.targetRef)">
        <label v-for="operation in BRANCH_INTEGRATION_OPERATIONS" :key="operation" class="flex items-center gap-gc-8 px-gc-8 py-gc-6" :data-integration-option="operation">
          <input v-model="selected" type="radio" :name="operationGroupName" :value="operation" :disabled="reason(operation) !== null || integration.pending">
          <span>{{ label(operation) }}</span>
          <span v-if="reason(operation) !== null" :class="operation === 'fastForward' && integration.choice.candidate.blockedReason === null ? 'text-tx2' : 'text-red'" data-integration-disabled-reason>{{ reason(operation) }}</span>
        </label>
      </div>
      <GcMessageRelay v-if="integration.error" :message="integration.error" />
      <div class="mt-gc-12 flex gap-gc-8">
        <button type="button" class="gc-settings-button" :disabled="integration.pending" @click="close">{{ copy.cancel }}</button>
        <button type="button" class="gc-settings-button" data-integration-confirm :disabled="integration.pending || reason(selected) !== null" @click="integration.run(selected)">{{ copy.confirm }}</button>
      </div>
    </template>
    <template v-else-if="integration.outcome?.kind === 'applied'">
      <GcMessageRelay :message="copy.applied(integration.outcome.operation, integration.outcome.movedCommits, integration.outcome.branchRef)" severity="info" />
      <p id="integration-result-commit-list-label" data-integration-commit-list-label class="mt-gc-8">
        {{ integration.outcome.operation === 'rebase' ? copy.originalCommitsBeforeRebase : copy.integratedCommits }}
      </p>
      <ul data-integration-moved-commits aria-labelledby="integration-result-commit-list-label" class="mt-gc-8 max-h-gc-150 overflow-y-auto font-mono text-gc-11">
        <li v-for="oid in integration.movedCommitIds" :key="oid">{{ oid }}</li>
      </ul>
      <button v-if="integration.movedCommitIds.length < integration.movedCommitCount" type="button" class="gc-settings-button mt-gc-8"
        data-integration-more-commits :disabled="integration.loadingCommits" @click="integration.loadMoreCommits()">
        {{ integration.loadingCommits ? copy.loadingCommits : copy.loadMoreCommits }}
        {{ copy.moreCommits(integration.movedCommitCount - integration.movedCommitIds.length) }}
      </button>
      <p class="mt-gc-8 font-mono text-gc-11" data-integration-undo>{{ copy.undoReference(integration.outcome.undoRef) }}</p>
      <GcMessageRelay v-if="integration.error" :message="integration.error" />
      <div class="mt-gc-12 flex gap-gc-8">
        <button type="button" class="gc-settings-button" data-integration-undo-action :disabled="integration.pending" @click="integration.undo()">{{ copy.undo }}</button>
        <button type="button" class="gc-settings-button" :disabled="integration.pending" @click="close">{{ copy.dismiss }}</button>
      </div>
    </template>
    <template v-else-if="integration.outcome?.kind === 'undone'">
      <GcMessageRelay :message="copy.undone(integration.outcome.branchRef)" severity="info" />
      <button type="button" class="gc-settings-button mt-gc-12" @click="close">{{ copy.dismiss }}</button>
    </template>
    <template v-else-if="integration.outcome?.kind === 'conflicted'">
      <p role="alert" data-integration-conflict>{{ copy.conflicted }}</p>
      <p v-for="path in integration.outcome.paths" :key="path" class="font-mono text-gc-11">{{ path }}</p>
      <button type="button" class="gc-settings-button mt-gc-12" data-integration-inspect-conflicts @click="emit('inspectConflicts', integration.outcome.worktreePath, integration.outcome.sourceWorktreePath); close()">{{ copy.inspectConflicts }}</button>
    </template>
    <template v-else-if="integration.error !== null">
      <GcMessageRelay  :message="integration.error" />
      <button type="button" class="gc-settings-button mt-gc-12" @click="close">{{ copy.dismiss }}</button>
    </template>
  </GcModal>
</template>
