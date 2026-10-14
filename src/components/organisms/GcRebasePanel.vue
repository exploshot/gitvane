<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcRebaseStep from '@/components/molecules/GcRebaseStep.vue'
import GcRebaseRecoveryList from '@/components/molecules/GcRebaseRecoveryList.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import { rebaseGroups } from '@/composables/useRebasePlan'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { REBASE_COPY, REBASE_RECOVERY_PHASES, REBASE_STEP_PAGE_SIZE } from '@/constants/rebase'
import { useRebaseStore } from '@/stores/rebase'
import { useConflictStore } from '@/stores/conflict'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { isSchedulerSaturated } from '@/utils/ipcError'

const repository = useRepositoryStore()
const { repoPath, loadState, commitGraph } = storeToRefs(repository)
const { activeTabId } = storeToRefs(useWorkspaceStore())
const rebase = useRebaseStore()
const conflict = useConflictStore()
const session = computed(() => repoPath.value === null ? null : rebase.sessionFor(repoPath.value))
useBackgroundStatusTask({
  kind: 'component-progress', active: () => session.value?.busy === true,
  repoPath: () => repoPath.value, subject: () => REBASE_COPY.busy,
  failure: () => isSchedulerSaturated(session.value?.error) ? null : session.value?.error?.message ?? null,
  failureCode: () => session.value?.error?.code ?? null,
})
const sequencerPath = computed(() => session.value?.recovery?.phase === 'conflict' ? session.value.execution?.pause?.sequencerPath ?? null : null)
const conflictPending = computed(() => sequencerPath.value !== null && (conflict.repoPath !== sequencerPath.value
  || conflict.loadState !== 'ready' || conflict.conflicts.length > 0))
watch([repoPath, loadState], ([path, state]) => {
  if (path !== null && state === 'ready') void rebase.loadRecoveries(path)
}, { immediate: true })
watch(() => session.value?.busy, (busy, previous) => {
  if (previous === true && busy === false && repoPath.value !== null) void rebase.loadRecoveries(repoPath.value)
})
const recoveriesLoading = computed(() => session.value?.recoveryState === 'loading')
useBackgroundStatusTask({ kind: 'component-progress', active: () => recoveriesLoading.value,
  repoPath: () => repoPath.value, subject: () => REBASE_COPY.discovering,
  failure: () => isSchedulerSaturated(session.value?.recoveryError) ? null : session.value?.recoveryError?.message ?? null })
const stepPage = ref(0)
const locked = computed(() => session.value === null || session.value.busy ||
  session.value.execution !== null || session.value.executionFailed || loadState.value !== 'ready')
const commitsByOid = computed(() => new Map(commitGraph.value.map((commit) => [commit.sha, commit])))
const rows = computed(() => {
  const plan = session.value?.plan
  if (!plan) return []
  const groups = rebaseGroups(plan)
  return plan.steps.map((step, index) => {
    const commit = commitsByOid.value.get(step.commitOid)
    return { step, group: groups[index], summary: commit ? commit.summary : REBASE_COPY.unavailable }
  })
})
const pageCount = computed(() => Math.max(1, Math.ceil(rows.value.length / REBASE_STEP_PAGE_SIZE)))
const currentPage = computed(() => Math.min(stepPage.value, pageCount.value - 1))
const visibleRows = computed(() => rows.value.slice(
  currentPage.value * REBASE_STEP_PAGE_SIZE,
  (currentPage.value + 1) * REBASE_STEP_PAGE_SIZE,
))
watch(() => session.value?.plan, () => { stepPage.value = 0 })
</script>

<template>
  <section :aria-label="REBASE_COPY.heading" :aria-busy="session?.busy === true" class="min-w-0">
    <GcSurface variant="island" class="flex flex-col gap-gc-12 p-gc-16">
      <GcSectionHeader variant="panel" :title="REBASE_COPY.heading" />
      <GcEmptyState v-if="!session || repoPath === null" icon="branch" :line="REBASE_COPY.idle" />
      <template v-else>
        <GcRebaseRecoveryList :recoveries="session.recoveries" :unavailable-recoveries="session.unavailableRecoveries" :loading="session.recoveryState === 'loading'" :ready="session.recoveryState === 'ready'" :busy="session.busy" :selected-path="session.recovery?.execution.pause?.sequencerPath ?? null" @refresh="rebase.loadRecoveries(repoPath)" @select="rebase.selectRecovery(repoPath, $event)" />

        
        <div v-if="session.execution" role="status" class="flex flex-col gap-gc-8 rounded-gc-8 border p-gc-12" :class="session.execution.pause ? 'border-amber bg-running' : 'border-bd bg-passed'">
          <GcStatusPill :tone="session.recovery?.phase === 'aborted' ? 'neutral' : session.execution.pause ? 'warning' : 'success'" :label="session.recovery?.phase === 'aborted' ? REBASE_COPY.aborted : session.execution.pause ? REBASE_COPY.paused : REBASE_COPY.completed" />
          <template v-if="session.recovery">
            <p class="text-gc-13 text-tx">{{ REBASE_RECOVERY_PHASES[session.recovery.phase] }}</p>
          </template>
          <dl class="break-all text-gc-13 text-tx">
            <dt>{{ REBASE_COPY.sequencerHead }}</dt><dd><GcOidToken :oid="session.execution.sequencerHeadOid" mode="full" /></dd>
            <dt>{{ REBASE_COPY.applied }}</dt><dd>{{ session.execution.appliedStepCount }}</dd>
            <template v-if="session.execution.pause">
              <dt>{{ REBASE_COPY.stopped }}</dt><dd><GcOidToken :oid="session.execution.pause.editCommitOid" mode="full" /></dd>
              <dt>{{ REBASE_COPY.next }}</dt><dd>{{ session.execution.pause.nextStepIndex }}</dd>
              <dt>{{ REBASE_COPY.sequencerPath }}</dt><dd>{{ session.execution.pause.sequencerPath }}</dd>
            </template>
          </dl>
          <template v-if="session.execution.pause">
            <GcButton v-if="session.recovery?.canContinue !== false" :disabled="session.busy || loadState !== 'ready' || session.recoveryState !== 'ready' || session.recovery === null || conflictPending" variant="primary" @click="rebase.continuePlan(repoPath, activeTabId)">{{ REBASE_COPY.continue }}</GcButton>
            <GcButton v-if="session.recovery?.canAbort" :disabled="session.busy || session.recoveryState !== 'ready'" data-rebase-abort @click="rebase.requestAbort(repoPath)">{{ REBASE_COPY.abort }}</GcButton>
            <GcButton v-if="session.recovery?.phase === 'aborted'" :disabled="session.busy" @click="rebase.closeAbortedRecovery(repoPath)">{{ REBASE_COPY.closeRecovery }}</GcButton>
          </template>
        </div>
        <GcConflictResolutionPanel v-if="sequencerPath !== null" :repo-path="sequencerPath" class="min-h-0" />
        <GcModal v-if="session.abortConfirmation" open role="alertdialog" :title="REBASE_COPY.abort" @close="rebase.cancelAbort(repoPath)">
          <p class="break-all font-mono text-gc-12 text-tx2">{{ session.abortConfirmation.pause.sequencerPath }}</p>
          <template #actions>
            <GcButton autofocus data-rebase-abort-cancel @click="rebase.cancelAbort(repoPath)">{{ REBASE_COPY.cancelAbort }}</GcButton>
            <GcButton variant="primary" :disabled="session.busy" data-rebase-abort-confirm @click="rebase.confirmAbort(repoPath)">{{ REBASE_COPY.confirmAbort }}</GcButton>
          </template>
        </GcModal>
        <fieldset :disabled="session.busy || !!session.execution?.pause || session.executionFailed || loadState !== 'ready'" class="flex flex-col gap-gc-8">
          <GcFormField class="flex flex-col gap-gc-4 text-gc-12 text-tx2" :label="REBASE_COPY.upstream">
            
            <GcTextInput v-model="session.upstreamOid" surface="raised" class="p-gc-6 text-tx" />
          </GcFormField>
          <GcFormField class="flex flex-col gap-gc-4 text-gc-12 text-tx2" :label="REBASE_COPY.head">
            
            <GcTextInput v-model="session.headOid" surface="raised" class="p-gc-6 text-tx" />
          </GcFormField>
          <GcButton :disabled="recoveriesLoading || !session.upstreamOid.trim() || !session.headOid.trim()" @click="rebase.buildPlan(repoPath)">{{ REBASE_COPY.build }}</GcButton>
        </fieldset>
        <template v-if="session.plan">
          <GcEmptyState v-if="!rows.length" icon="clock" :line="REBASE_COPY.empty" />
          <nav v-if="pageCount > 1" class="flex gap-gc-8" :aria-label="REBASE_COPY.heading">
            <GcButton data-rebase-steps-previous :disabled="currentPage === 0" @click="stepPage = currentPage - 1">{{ REBASE_COPY.previousSteps }}</GcButton>
            <GcButton data-rebase-steps-next :disabled="currentPage + 1 >= pageCount" @click="stepPage = currentPage + 1">{{ REBASE_COPY.nextSteps }}</GcButton>
          </nav>
          <ol class="flex flex-col gap-gc-8">
            <GcRebaseStep
              v-for="(row, index) in visibleRows" :key="row.step.commitOid"
              :step="row.step" :summary="row.summary" :group="row.group"
              :first="currentPage * REBASE_STEP_PAGE_SIZE + index === 0" :last="currentPage * REBASE_STEP_PAGE_SIZE + index === rows.length - 1" :disabled="locked"
              @action="rebase.changeAction(repoPath, currentPage * REBASE_STEP_PAGE_SIZE + index, $event)"
              @message="rebase.changeMessage(repoPath, currentPage * REBASE_STEP_PAGE_SIZE + index, $event)"
              @move="rebase.moveStep(repoPath, currentPage * REBASE_STEP_PAGE_SIZE + index, $event)"
           />
          </ol>
          <GcButton :disabled="locked || recoveriesLoading || !rows.length" variant="primary" @click="rebase.executePlan(repoPath, activeTabId)">{{ REBASE_COPY.execute }}</GcButton>
        </template>
      </template>
    </GcSurface>
  </section>
</template>
