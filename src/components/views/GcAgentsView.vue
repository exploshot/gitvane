<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { startAgentRun, getAgentAuthorArtifact } from '@/api/agentRuns'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcAgentRunRow from '@/components/molecules/GcAgentRunRow.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcAgentToolingPanel from '@/components/organisms/GcAgentToolingPanel.vue'
import GcAgentBusPanel from '@/components/organisms/GcAgentBusPanel.vue'
import GcAgentMailboxControl from '@/components/organisms/GcAgentMailboxControl.vue'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import {
  AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES, AGENT_AUTHOR_RUN_ID_PATTERN,
  AGENT_AUTHOR_TASK_PREFIX, AGENT_RUN_COPY, AGENT_RUN_GROUPS,
} from '@/constants/agentRuns'
import { AGENT_TOOLING_COPY } from '@/constants/agentTooling'
import { LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useAgentRunsStore } from '@/stores/agentRuns'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { AgentRunId, BusPrincipalId } from '@/types/generated/bindings'
import type { AgentRunAction } from '@/stores/agentRuns'

const repository = useRepositoryStore()
const agentRuns = useAgentRunsStore()
const localPullRequests = useLocalPullRequestsStore()
const shell = useShellStore()
const workspace = useWorkspaceStore()
defineProps<{ busPrincipalId: BusPrincipalId | null }>()
const selectedRunId = ref<AgentRunId | null>(shell.agentRunTarget)
shell.agentRunTarget = null
let firstRepository = true
const instructions = ref('')
const authorTitle = ref('')
const authorPending = ref(false)
const publishPending = ref<AgentRunId | null>(null)
const authorMessage = ref<string | null>(null)
const authorError = ref<string | null>(null)

watch(() => repository.repoPath, path => {
  if (!firstRepository) selectedRunId.value = null
  firstRepository = false
  authorError.value = null
  authorMessage.value = null
  instructions.value = ''
  authorTitle.value = ''
  void agentRuns.open(path)
}, { immediate: true })
onBeforeUnmount(() => { agentRuns.stop() })

function act(runId: AgentRunId, action: AgentRunAction): void {
  const run = agentRuns.runs[runId]
  if (run !== undefined) void agentRuns.act(run, action)
}

async function startAuthor(): Promise<void> {
  const path = repository.repoPath
  const branch = repository.localBranches.find(candidate => candidate.isHead)
  const task = `${instructions.value.trim()}\n\n${AGENT_RUN_COPY.authorCommitInstruction}`
  const title = authorTitle.value.trim()
  if (path === null || branch === undefined || title.length === 0 || instructions.value.trim().length === 0 || authorPending.value) return
  if (new TextEncoder().encode(title).length > LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH) {
    authorError.value = AGENT_RUN_COPY.authorTitleTooLong
    return
  }
  if (new TextEncoder().encode(task).length > AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES) {
    authorError.value = AGENT_RUN_COPY.authorInstructionsTooLong
    return
  }
  authorPending.value = true
  authorError.value = null
  authorMessage.value = null
  try {
    await startAgentRun({
      runId: crypto.randomUUID().replace(AGENT_AUTHOR_RUN_ID_PATTERN, ''),
      repositoryPath: path,
      kind: 'author',
      taskRef: `${AGENT_AUTHOR_TASK_PREFIX}${branch.targetSha}:${title}`,
      requiredIsolation: 'microVm',
      input: { instructions: task, contextRefs: [], providerModel: null, accountPin: null },
    })
    instructions.value = ''
    authorTitle.value = ''
    authorMessage.value = AGENT_RUN_COPY.authorStarted
  } catch {
    authorError.value = AGENT_RUN_COPY.authorFailed
  } finally {
    authorPending.value = false
  }
}

async function publishAuthor(runId: AgentRunId): Promise<void> {
  const path = repository.repoPath
  if (path === null || publishPending.value !== null) return
  publishPending.value = runId
  authorError.value = null
  authorMessage.value = null
  try {
    const artifact = await getAgentAuthorArtifact(runId)
    if (repository.repoPath !== path) return
    if (artifact.kind === 'Unavailable') {
      authorMessage.value = AGENT_RUN_COPY.publishUnavailable
      return
    }
    const existing = await commands.openLocalPullRequest({ repository_path: path, id: artifact.data.id })
    if (existing.status === 'error' || existing.data.kind === 'Refused') {
      authorError.value = AGENT_RUN_COPY.publishFailed
      return
    }
    const current = existing.data.kind === 'Found' ? existing.data.data.record : null
    if (current !== null && current.head_oid === artifact.data.head_oid
      && (artifact.kind === 'Revision' || current.base_oid === artifact.data.base_oid)) {
      workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: current.id }, current.title)
      shell.navigate({ view: 'review', surface: shell.repositorySurface })
      authorMessage.value = AGENT_RUN_COPY.publishSucceeded
      return
    }
    const result = artifact.kind === 'New'
      ? await commands.createLocalPullRequest({
        repository_path: path,
        id: artifact.data.id,
        title: artifact.data.title,
        base: { kind: 'Commit', data: { oid: artifact.data.base_oid } },
        head: { kind: 'Commit', data: { oid: artifact.data.head_oid } },
      })
      : await commands.advanceLocalPullRequest({
        repository_path: path,
        id: artifact.data.id,
        expected_revision_oid: artifact.data.expected_revision_oid,
        head: { kind: 'Commit', data: { oid: artifact.data.head_oid } },
      })
    if (result.status === 'ok' && result.data.kind === 'Refused'
      && artifact.kind === 'New' && result.data.data.reason.kind === 'AlreadyExists') {
      const reopened = await commands.openLocalPullRequest({ repository_path: path, id: artifact.data.id })
      if (repository.repoPath !== path) return
      if (reopened.status === 'ok' && reopened.data.kind === 'Found'
        && reopened.data.data.record.id === artifact.data.id
        && reopened.data.data.record.base_oid === artifact.data.base_oid
        && reopened.data.data.record.head_oid === artifact.data.head_oid) {
        const record = reopened.data.data.record
        await localPullRequests.load(path)
        if (repository.repoPath !== path) return
        workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: record.id }, record.title)
        shell.navigate({ view: 'review', surface: shell.repositorySurface })
        authorMessage.value = AGENT_RUN_COPY.publishSucceeded
        return
      }
    }
    if (result.status === 'error' || result.data.kind === 'Refused') {
      authorError.value = AGENT_RUN_COPY.publishFailed
      return
    }
    if (repository.repoPath !== path) return
    const record = result.data.data.record
    await localPullRequests.load(path)
    if (repository.repoPath !== path) return
    workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: record.id }, record.title)
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    authorMessage.value = AGENT_RUN_COPY.publishSucceeded
  } catch {
    authorError.value = AGENT_RUN_COPY.publishFailed
  } finally {
    publishPending.value = null
  }
}
</script>

<template>
  <div class="flex h-full min-h-0 flex-col gap-gc-16 overflow-auto" data-ui="agent-runs.view">
    <h1 class="text-gc-16 font-semibold text-tx1">{{ AGENT_RUN_COPY.title }}</h1>
    <GcAgentBusPanel :principal-id="busPrincipalId ?? null" />
    <GcAgentMailboxControl v-if="agentRuns.phase === 'ready' && repository.repoPath !== null && selectedRunId !== null && agentRuns.runs[selectedRunId] !== undefined"
      :run-id="selectedRunId" :run-revision="agentRuns.runs[selectedRunId].revision" />
    <GcCard class="p-gc-14" data-ui="agent-author.form">
      <h2 class="text-gc-13 font-semibold text-tx2">{{ AGENT_RUN_COPY.authorTitle }}</h2>
      <p v-if="agentRuns.phase !== 'ready' || repository.repoPath === null || !repository.localBranches.some(branch => branch.isHead)" role="status">{{ AGENT_RUN_COPY.authorUnavailable }}</p>
      <template v-else>
        <label class="grid gap-gc-8">{{ AGENT_RUN_COPY.publishTitle }}
          <input v-model="authorTitle" :maxlength="LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH" data-ui="agent-author.title" class="border border-bd bg-elev p-gc-8">
        </label>
        <label class="grid gap-gc-8">{{ AGENT_RUN_COPY.authorInstructions }}
          <textarea v-model="instructions" data-ui="agent-author.instructions" class="border border-bd bg-elev p-gc-8" />
        </label>
        <GcButton :disabled="authorPending || authorTitle.trim().length === 0 || instructions.trim().length === 0" data-ui="agent-author.start" @click="startAuthor">{{ AGENT_RUN_COPY.authorStart }}</GcButton>
      </template>
      <p v-if="authorError" role="alert">{{ authorError }}</p>
      <p v-if="authorMessage" role="status">{{ authorMessage }}</p>
    </GcCard>
    <GcCard v-if="agentRuns.phase === 'repositoryUnavailable'" data-ui="agent-runs.unavailable">
      <GcEmptyState icon="warning" :line="AGENT_RUN_COPY.unavailable" :detail="AGENT_RUN_COPY.unavailableDetail" />
      <GcButton v-if="repository.repoPath" class="mx-gc-14 mb-gc-12" @click="agentRuns.open(repository.repoPath)">{{ AGENT_RUN_COPY.retry }}</GcButton>
    </GcCard>
    <GcCard v-else-if="agentRuns.phase === 'loading'" data-ui="agent-runs.loading">
      <GcEmptyState icon="spinner" :line="AGENT_RUN_COPY.loading" />
    </GcCard>
    <GcCard v-else-if="agentRuns.phase === 'error'" data-ui="agent-runs.error" class="p-gc-14">
      <p>{{ AGENT_RUN_COPY.failed }}</p>
      <p v-if="agentRuns.error" class="text-gc-11_5 text-tx3">{{ agentRuns.error }}</p>
      <GcButton class="mt-gc-12" @click="agentRuns.open(repository.repoPath)">{{ AGENT_RUN_COPY.retry }}</GcButton>
    </GcCard>
    <template v-else-if="agentRuns.phase === 'ready'">
      <GcCard v-if="Object.keys(agentRuns.runs).length === 0" data-ui="agent-runs.empty">
        <GcEmptyState icon="agents" :line="AGENT_RUN_COPY.empty" />
      </GcCard>
      <template v-else>
        <GcCard v-for="group in AGENT_RUN_GROUPS" :key="group" class="p-gc-14" :data-group="group">
          <h2 class="text-gc-13 font-semibold text-tx2">{{ AGENT_RUN_COPY.groups[group] }} ({{ agentRuns.groupedRuns[group].length }})</h2>
          <ul>
            <template v-for="run in agentRuns.groupedRuns[group]" :key="run.runId">
              <GcAgentRunRow :run="run" :busy="agentRuns.pending[run.runId] === true" @action="act" />
              <li class="pb-gc-8">
                <GcButton size="row" :data-ui="`agent-tooling.select.${run.runId}`" @click="selectedRunId = run.runId">{{ AGENT_TOOLING_COPY.selectRun }}</GcButton>
                <template v-if="run.kind === 'author' && run.state === 'completed'">
                  <GcButton size="row" :disabled="publishPending !== null"
                    :data-ui="`agent-author.publish.${run.runId}`" @click="publishAuthor(run.runId)">{{ AGENT_RUN_COPY.publish }}</GcButton>
                </template>
              </li>
            </template>
          </ul>
        </GcCard>
      </template>
      <GcCard v-if="selectedRunId === null" class="p-gc-14" data-ui="agent-tooling.prompt">{{ AGENT_TOOLING_COPY.noRun }}</GcCard>
      <GcAgentToolingPanel v-else-if="repository.repoPath !== null && agentRuns.runs[selectedRunId] !== undefined"
        :key="selectedRunId" :repository-path="repository.repoPath" :run-id="selectedRunId" />
      <GcCard class="p-gc-14" data-ui="agent-runs.worktrees">
        <h2 class="text-gc-13 font-semibold text-tx2">{{ AGENT_RUN_COPY.worktrees }}</h2>
        <ul>
          <li v-for="row in agentRuns.owners" :key="row.worktree.path" class="py-gc-6 text-gc-12 text-tx2">
            <span>{{ row.worktree.path }}</span>
            <span v-if="row.availability === 'unavailable' || row.worktree.unavailableReason" class="ml-gc-8 text-tx3">{{ AGENT_RUN_COPY.worktreeUnavailable }}</span>
            <GcButton v-else-if="row.owner && agentRuns.runs[row.owner.runId]" size="row"
              :data-ui="`agent-runs.owner.${row.owner.runId}`" @click="selectedRunId = row.owner.runId">{{ row.owner.runId }}</GcButton>
            <span v-else class="ml-gc-8 text-tx3">{{ AGENT_RUN_COPY.noOwner }}</span>
          </li>
        </ul>
      </GcCard>
    </template>
    <GcAgentHistoryPanel v-if="selectedRunId !== null" :key="selectedRunId"
      :run-id="selectedRunId" :revision="agentRuns.runs[selectedRunId]?.revision ?? 0" />
  </div>
</template>
