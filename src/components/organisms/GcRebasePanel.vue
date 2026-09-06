<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcRebaseStep from '@/components/molecules/GcRebaseStep.vue'
import { rebaseGroups } from '@/composables/useRebasePlan'
import { REBASE_COPY } from '@/constants/rebase'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'

const repository = useRepositoryStore()
const { repoPath, loadState, commitGraph } = storeToRefs(repository)
const { activeTabId } = storeToRefs(useWorkspaceStore())
const rebase = useRebaseStore()
const session = computed(() => repoPath.value === null ? null : rebase.sessionFor(repoPath.value))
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
</script>

<template>
  <section :aria-label="REBASE_COPY.heading" :aria-busy="session?.busy === true" class="min-w-0">
    <GcCard class="flex flex-col gap-gc-12 p-gc-16">
      <h2 class="text-gc-15 font-semibold text-tx">{{ REBASE_COPY.heading }}</h2>
      <p v-if="!session || repoPath === null" class="text-gc-13 text-tx2">{{ REBASE_COPY.idle }}</p>
      <template v-else>
        <p v-if="loadState !== 'ready'" class="text-gc-13 text-tx2">{{ REBASE_COPY.unavailableRepository }}</p>
        <div v-if="session.error" role="alert" class="break-words text-gc-13 text-red">
          {{ session.error.code }}: {{ session.error.message }}
        </div>
        <p v-if="session.executionFailed" role="alert" class="text-gc-13 text-amber">{{ REBASE_COPY.uncertain }}</p>
        <div v-if="session.execution" role="status" class="flex flex-col gap-gc-8 rounded-gc-8 border p-gc-12" :class="session.execution.pause ? 'border-amber bg-running' : 'border-bd bg-passed'">
          <GcStatusPill :tone="session.execution.pause ? 'running' : 'passed'" :label="session.execution.pause ? REBASE_COPY.paused : REBASE_COPY.completed" />
          <dl class="break-all text-gc-13 text-tx">
            <dt>{{ REBASE_COPY.sequencerHead }}</dt><dd>{{ session.execution.sequencerHeadOid }}</dd>
            <dt>{{ REBASE_COPY.applied }}</dt><dd>{{ session.execution.appliedStepCount }}</dd>
            <template v-if="session.execution.pause">
              <dt>{{ REBASE_COPY.stopped }}</dt><dd>{{ session.execution.pause.editCommitOid }}</dd>
              <dt>{{ REBASE_COPY.next }}</dt><dd>{{ session.execution.pause.nextStepIndex }}</dd>
              <dt>{{ REBASE_COPY.sequencerPath }}</dt><dd>{{ session.execution.pause.sequencerPath }}</dd>
            </template>
          </dl>
          <template v-if="session.execution.pause">
            <p class="text-gc-13 text-tx">{{ REBASE_COPY.instructions }}</p>
            <GcButton :disabled="session.busy || loadState !== 'ready'" variant="primary" @click="rebase.continuePlan(repoPath, activeTabId)">{{ REBASE_COPY.continue }}</GcButton>
          </template>
        </div>
        <fieldset :disabled="session.busy || !!session.execution?.pause || session.executionFailed || loadState !== 'ready'" class="flex flex-col gap-gc-8">
          <label class="flex flex-col gap-gc-4 text-gc-12 text-tx2">
            {{ REBASE_COPY.upstream }}
            <input v-model="session.upstreamOid" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
          </label>
          <label class="flex flex-col gap-gc-4 text-gc-12 text-tx2">
            {{ REBASE_COPY.head }}
            <input v-model="session.headOid" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
          </label>
          <GcButton :disabled="!session.upstreamOid.trim() || !session.headOid.trim()" @click="rebase.buildPlan(repoPath)">{{ REBASE_COPY.build }}</GcButton>
        </fieldset>
        <template v-if="session.plan">
          <p v-if="!rows.length" class="text-gc-13 text-tx2">{{ REBASE_COPY.empty }}</p>
          <ol class="flex flex-col gap-gc-8">
            <GcRebaseStep
              v-for="(row, index) in rows" :key="row.step.commitOid"
              :step="row.step" :summary="row.summary" :group="row.group"
              :first="index === 0" :last="index === rows.length - 1" :disabled="locked"
              @action="rebase.changeAction(repoPath, index, $event)"
              @message="rebase.changeMessage(repoPath, index, $event)"
              @move="rebase.moveStep(repoPath, index, $event)"
            />
          </ol>
          <GcButton :disabled="locked || !rows.length" variant="primary" @click="rebase.executePlan(repoPath, activeTabId)">{{ REBASE_COPY.execute }}</GcButton>
        </template>
        <p v-if="session.busy" role="status" class="text-gc-13 text-tx2">{{ REBASE_COPY.busy }}</p>
        <p class="text-gc-12 text-tx3">{{ REBASE_COPY.noAbort }}</p>
      </template>
    </GcCard>
  </section>
</template>
