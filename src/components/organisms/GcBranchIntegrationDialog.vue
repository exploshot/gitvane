<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { computed, ref, watch } from 'vue'

import GcModal from '@/components/atoms/GcModal.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import { BRANCH_INTEGRATION_COPY as copy, BRANCH_INTEGRATION_OPERATIONS, branchIntegrationReason } from '@/constants/branchIntegration'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import { useMessagesStore } from '@/stores/messages'
import type { BranchIntegrationOperation } from '@/types/generated/bindings'

const emit = defineEmits<{ inspectConflicts: [path: string, sourceWorktreePath: string | null] }>()
const integration = useBranchIntegrationStore()
const messages = useMessagesStore()
const selected = ref<BranchIntegrationOperation>('merge')
watch(() => integration.error, (error) => {
  if (error === null || messages.items.some(item => item.text === error)) return
  messages.add({ key: `branch-integration:${error}`, severity: 'error', source: copy.resultTitle, text: error })
})
watch(() => integration.outcome, (outcome) => {
  if (outcome?.kind === 'applied') {
    const message = copy.applied(outcome.operation, outcome.movedCommits, outcome.branchRef)
    messages.add({ key: `branch-integration:${outcome.resultOid}`, severity: 'success', source: copy.resultTitle, text: message })
  } else if (outcome?.kind === 'conflicted') {
    messages.add({ key: `branch-integration-conflict:${outcome.worktreePath}`, severity: 'warning', source: copy.resultTitle, text: copy.conflicted })
  }
}, { immediate: true })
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

const options = computed(() => BRANCH_INTEGRATION_OPERATIONS.map(operation => ({
  value: operation, label: label(operation), disabled: reason(operation) !== null,
  hint: reason(operation) ?? undefined, dataIntegrationOption: operation,
})))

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
        <li v-for="oid in integration.movedCommitIds" :key="oid"><GcOidToken :oid="oid" mode="full" /></li>
      </ul>
      <GcButton size="compact" v-if="integration.movedCommitIds.length < integration.movedCommitCount" class="mt-gc-8"
        data-integration-more-commits :disabled="integration.loadingCommits" @click="integration.loadMoreCommits()">
        {{ integration.loadingCommits ? copy.loadingCommits : copy.loadMoreCommits }}
        {{ copy.moreCommits(integration.movedCommitCount - integration.movedCommitIds.length) }}
      </GcButton>
      <GcSegmentedControl class="mt-gc-8" :label="copy.title(selected, integration.choice.preview.sourceRef, integration.choice.candidate.targetRef)"
        :model-value="selected" :options="options" :disabled="integration.pending" selection-role="radiogroup" layout="stacked" native-radio
        @update:model-value="selected = $event" />
    </template>
    <template v-else-if="integration.outcome?.kind === 'applied'">
      <p id="integration-result-commit-list-label" data-integration-commit-list-label class="mt-gc-8">
        {{ integration.outcome.operation === 'rebase' ? copy.originalCommitsBeforeRebase : copy.integratedCommits }}
      </p>
      <ul data-integration-moved-commits aria-labelledby="integration-result-commit-list-label" class="mt-gc-8 max-h-gc-150 overflow-y-auto font-mono text-gc-11">
        <li v-for="oid in integration.movedCommitIds" :key="oid"><GcOidToken :oid="oid" mode="full" /></li>
      </ul>
      <GcButton size="compact" v-if="integration.movedCommitIds.length < integration.movedCommitCount" class="mt-gc-8"
        data-integration-more-commits :disabled="integration.loadingCommits" @click="integration.loadMoreCommits()">
        {{ integration.loadingCommits ? copy.loadingCommits : copy.loadMoreCommits }}
        {{ copy.moreCommits(integration.movedCommitCount - integration.movedCommitIds.length) }}
      </GcButton>
      <p class="mt-gc-8 font-mono text-gc-11" data-integration-undo>{{ copy.undoReference(integration.outcome.undoRef) }}</p>
    </template>
    <template v-else-if="integration.outcome?.kind === 'undone'">
    </template>
    <template v-else-if="integration.outcome?.kind === 'conflicted'">
      
      <p v-for="path in integration.outcome.paths" :key="path" class="font-mono text-gc-11">{{ path }}</p>
    </template>
    <template v-else-if="integration.error !== null">
    </template>
    <template #actions>
      <template v-if="integration.choice !== null">
        <GcButton size="compact" :disabled="integration.pending" @click="close">{{ copy.cancel }}</GcButton>
        <GcButton size="compact" variant="primary" data-integration-confirm :disabled="integration.pending || reason(selected) !== null" @click="integration.run(selected)">{{ copy.confirm }}</GcButton>
      </template>
      <template v-else-if="integration.outcome?.kind === 'applied'">
        <GcButton size="compact" data-integration-undo-action :disabled="integration.pending" @click="integration.undo()">{{ copy.undo }}</GcButton>
        <GcButton size="compact" variant="primary" :disabled="integration.pending" @click="close">{{ copy.dismiss }}</GcButton>
      </template>
      <GcButton v-else-if="integration.outcome?.kind === 'conflicted'" size="compact" variant="primary" data-integration-inspect-conflicts @click="emit('inspectConflicts', integration.outcome.worktreePath, integration.outcome.sourceWorktreePath); close()">{{ copy.inspectConflicts }}</GcButton>
      <GcButton v-else size="compact" variant="primary" @click="close">{{ copy.dismiss }}</GcButton>
    </template>
  </GcModal>
</template>
