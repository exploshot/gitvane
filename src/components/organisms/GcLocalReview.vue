<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, reactive, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { getLocalAgentReviewCapability, listLocalAgentReviews, settleLocalAgentSuggestion, startLocalAgentReview } from '@/api/localAgentReview'
import type { AgentReviewUnavailable, LocalAgentReviewReport, LocalAgentSuggestion } from '@/api/localAgentReview'
import { LOCAL_AGENT_REVIEW_COPY as agentCopy, LOCAL_AGENT_SUGGESTION_STATE_COPY as agentStateCopy } from '@/constants/localAgentReview'
import { pendingAgentSuggestionsForLine } from '@/constants/localAgentReview'

import GcButton from '@/components/atoms/GcButton.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import { menuItem } from '@/constants/contextMenu'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { diffFilePath } from '@/composables/useDiffStats'
import { DIFF_COPY } from '@/constants/diff'
import { AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES, AGENT_AUTHOR_REVISION_PREFIX, AGENT_AUTHOR_RUN_ID_PATTERN } from '@/constants/agentRuns'
import { AGENT_RUN_COPY } from '@/constants/agentRuns'
import { startAgentRun } from '@/api/agentRuns'
import { useShellStore } from '@/stores/shell'
import type { LocalMergeConfirmationOperation } from '@/constants/destructiveConfirmation'
import {
  LOCAL_PULL_REQUEST_COPY as copy,
  localCheckVerdictCopy,
} from '@/constants/localPullRequests'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { LocalReviewState } from '@/stores/localPullRequests'
import type { DiffLine, LocalMergeStrategy } from '@/types/generated/bindings'

const props = defineProps<{ review: LocalReviewState; tabId: string }>()
const localPullRequests = useLocalPullRequestsStore()
const messages = useMessagesStore()
const backgroundTasks = useBackgroundTasksStore()
const shell = useShellStore()
const revisionPending = ref<string | null>(null)
const revisionNotice = ref<string | null>(null)
const historyPurge = useHistoryPurgeStore()
const replies = reactive<Record<string, string>>({})
const targetBranch = ref('')
const advanceHeadRef = ref('')
const mergeConfirmation = ref<LocalMergeConfirmationOperation | null>(null)
const selectedFile = computed(() => props.review.files.find((file) => diffFilePath(file) === props.review.selectedPath)
  ?? props.review.files[0] ?? null)
const selectedPath = computed(() => selectedFile.value === null ? null : diffFilePath(selectedFile.value))
const checkStatus = computed(() => props.review.checkVerdict?.kind === 'Red'
  ? '' : localCheckVerdictCopy(props.review.checkVerdict))
const agentReports = ref<LocalAgentReviewReport[]>([])
watch(() => [agentReports.value, props.review.record?.revision_oid] as const, ([reports, revision]) => {
  for (const report of reports) {
    for (const suggestion of report.suggestions) {
      if (suggestion.state === 'pending' && suggestion.sourceRevisionOid !== revision) {
        backgroundTasks.warn({ kind: 'component-progress', repoPath: props.review.identity.repoPath,
          subject: agentCopy.tab, identityKey: suggestion.id }, agentCopy.stale)
      }
    }
  }
})
const agentUnavailable = ref<AgentReviewUnavailable | null>(null)
const agentLoading = ref(false)
const agentRunning = ref(false)
watch(() => props.review.advanceError, error => {
  if (error) messages.add({ key: `local-review:advance:${props.tabId}`, severity: 'error', source: copy.title, text: error })
})
watch(() => props.review.mergeError, error => {
  if (error) messages.add({ key: `local-review:merge:${props.tabId}`, severity: 'error', source: copy.title, text: error })
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => agentRunning.value,
  repoPath: () => props.review.identity.repoPath, subject: () => agentCopy.running,
  identityKey: () => props.review.identity.localPullRequestId,
  failure: () => agentUnavailable.value === null ? null : agentCopy.unavailable[agentUnavailable.value] })
useBackgroundStatusTask({ kind: 'component-progress', active: () => agentLoading.value,
  repoPath: () => props.review.identity.repoPath, subject: () => agentCopy.running,
  identityKey: () => `${props.review.identity.localPullRequestId}:list`,
  failure: () => agentUnavailable.value === null ? null : agentCopy.unavailable[agentUnavailable.value] })
const agentSettling = ref<string | null>(null)
const agentCapable = ref(false)
const agentStartUnavailable = computed(() => agentUnavailable.value === 'repositoryUnavailable'
  || agentUnavailable.value === 'pullRequestUnavailable'
  || agentUnavailable.value === 'storageUnavailable'
  || agentUnavailable.value === 'runtimeUnavailable')
let agentGeneration = 0
const agentIdentity = computed(() => ({
  repositoryPath: props.review.identity.repoPath,
  localPullRequestId: props.review.identity.localPullRequestId,
}))
function setAgentUnavailable(reason: AgentReviewUnavailable): void {
  agentReports.value = []
  agentUnavailable.value = reason
}
function suggestionsForLine(line: DiffLine): LocalAgentSuggestion[] {
  return pendingAgentSuggestionsForLine(agentReports.value, props.review.record?.revision_oid ?? null, selectedFile.value, line)
}

async function loadAgentReviews(): Promise<void> {
  const generation = ++agentGeneration
  agentLoading.value = true
  agentUnavailable.value = null
  try {
    const [capable, result] = await Promise.all([getLocalAgentReviewCapability(), listLocalAgentReviews(agentIdentity.value)])
    if (generation !== agentGeneration) return
    agentCapable.value = capable
    if (result.kind === 'available') agentReports.value = result.data.reports
    else setAgentUnavailable(result.data)
  } catch {
    if (generation === agentGeneration) { agentCapable.value = false; setAgentUnavailable('storageUnavailable') }
  } finally {
    if (generation === agentGeneration) agentLoading.value = false
  }
}

async function startAgentReview(): Promise<void> {
  const revision = props.review.record?.revision_oid
  if (revision === undefined || agentRunning.value) return
  const generation = agentGeneration
  agentRunning.value = true
  agentUnavailable.value = null
  try {
    await localPullRequests.runChecks(props.tabId)
    if (generation !== agentGeneration) return
    const result = await startLocalAgentReview(agentIdentity.value, revision)
    if (generation !== agentGeneration) return
    if (result.kind === 'available') agentReports.value = [result.data, ...agentReports.value]
    else setAgentUnavailable(result.data)
  } catch {
    if (generation === agentGeneration) setAgentUnavailable('runtimeUnavailable')
  } finally {
    if (generation === agentGeneration) agentRunning.value = false
  }
}

async function settleAgentSuggestion(suggestion: LocalAgentSuggestion, accept: boolean): Promise<void> {
  const revision = props.review.record?.revision_oid
  if (revision === undefined || agentSettling.value !== null || suggestion.sourceRevisionOid !== revision) return
  const generation = agentGeneration
  agentSettling.value = suggestion.id
  agentUnavailable.value = null
  try {
    const result = await settleLocalAgentSuggestion(agentIdentity.value, revision, suggestion.id, accept)
    if (generation !== agentGeneration) return
    if (result.kind === 'unavailable') { setAgentUnavailable(result.data); return }
    suggestion.state = result.kind === 'accepted' ? 'accepted' : 'rejected'
    if (result.kind === 'accepted') {
      await localPullRequests.loadReview(props.tabId)
      if (generation === agentGeneration) {
        agentSettling.value = null
        await loadAgentReviews()
      }
    }
  } catch {
    if (generation === agentGeneration) setAgentUnavailable('storageUnavailable')
  } finally {
    if (generation === agentGeneration) agentSettling.value = null
  }
}

function selectFile(event: Event): void {
  if (event.target instanceof HTMLSelectElement) localPullRequests.selectFile(props.tabId, event.target.value)
}

function showSection(section: LocalReviewState['section']): void {
  localPullRequests.showSection(props.tabId, section)
}

async function reply(threadId: string): Promise<void> {
  const submittedBody = replies[threadId] ?? ''
  const body = submittedBody.trim()
  if (body.length === 0) return
  if (await localPullRequests.replyThread(props.tabId, threadId, body)
    && replies[threadId] === submittedBody) replies[threadId] = ''
}

function resolve(threadId: string, resolved: boolean): void {
  void localPullRequests.resolveThread(props.tabId, threadId, resolved)
}

async function revise(threadId: string): Promise<void> {
  const record = props.review.record
  const thread = props.review.threads.find(item => item.id === threadId)
  if (record === null || record.state !== 'open' || thread === undefined || revisionPending.value !== null) {
    messages.add({ key: `local-review:revision:${props.tabId}`, severity: 'error', source: copy.title, text: copy.revisionUnavailable })
    return
  }
  const humanComments = thread.comments.filter(comment => comment.author.kind === 'human')
  if (humanComments.length === 0) {
    messages.add({ key: `local-review:revision:${props.tabId}`, severity: 'error', source: copy.title, text: copy.revisionUnavailable })
    return
  }
  const instructions = `${AGENT_RUN_COPY.authorFeedbackInstruction} ${thread.anchor.filePath}:${thread.anchor.lineStart}\n${humanComments.map(comment => comment.body).join('\n')}\n\n${AGENT_RUN_COPY.authorCommitInstruction}`
  if (new TextEncoder().encode(instructions).length > AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES) {
    messages.add({ key: `local-review:revision:${props.tabId}`, severity: 'error', source: copy.title, text: copy.revisionUnavailable })
    return
  }
  revisionPending.value = threadId
  revisionNotice.value = null
  try {
    await startAgentRun({
      runId: crypto.randomUUID().replace(AGENT_AUTHOR_RUN_ID_PATTERN, ''),
      repositoryPath: props.review.identity.repoPath,
      kind: 'author',
      taskRef: `${AGENT_AUTHOR_REVISION_PREFIX}${record.id}:${record.revision_oid}:${record.head_oid}`,
      displayName: null,
      provider: null,
      ticketRef: null,
      requiredIsolation: 'microVm',
      input: { instructions, contextRefs: [], providerModel: null, accountPin: null },
    })
    revisionNotice.value = copy.revisionStarted
    shell.navigate({ view: 'agents', surface: shell.repositorySurface })
  } catch {
    messages.add({ key: `local-review:revision:${props.tabId}`, severity: 'error', source: copy.title, text: copy.revisionFailed })
  } finally {
    revisionPending.value = null
  }
}

function openMerge(strategy: LocalMergeStrategy): void {
  const target = targetBranch.value.trim()
  if (target.length === 0) return
  mergeConfirmation.value = { kind: 'mergeLocalPullRequest', strategy, targetBranch: target }
}

async function confirmMerge(): Promise<void> {
  const operation = mergeConfirmation.value
  if (operation === null) return
  if (await localPullRequests.merge(props.tabId, operation.strategy, operation.targetBranch)) {
    mergeConfirmation.value = null
  }
}

async function advanceHead(): Promise<void> {
  if (await localPullRequests.advance(props.tabId, advanceHeadRef.value)) advanceHeadRef.value = ''
}

watch(() => props.review.section, (section) => {
  if (section === 'comments') void localPullRequests.loadThreads(props.tabId)
  if (section === 'checks') void localPullRequests.loadChecks(props.tabId)
  if (section === 'agent') void loadAgentReviews()
}, { immediate: true })
watch(() => [props.tabId, props.review.identity.repoPath, props.review.identity.localPullRequestId] as const, () => {
  ++agentGeneration
  agentReports.value = []
  agentUnavailable.value = null
  agentLoading.value = false
  agentRunning.value = false
  agentSettling.value = null
  agentCapable.value = false
  for (const threadId of Object.keys(replies)) delete replies[threadId]
  targetBranch.value = ''
  advanceHeadRef.value = ''
  mergeConfirmation.value = null
  if (props.review.section === 'agent') void loadAgentReviews()
})
</script>

<template>
  <section class="local-review">
    <div v-if="review.record?.state === 'open'" class="local-review-actions" data-ui="local-review.advance">
      <label>{{ copy.advanceHeadLabel }} <GcTextInput v-model="advanceHeadRef" data-ui="local-review.advance-head-ref" /></label>
      <GcButton :disabled="review.advancePending || advanceHeadRef.trim().length === 0" data-ui="local-review.advance-submit" @click="advanceHead">{{ copy.advance }}</GcButton>
    </div>
    <nav class="local-review-tabs" :aria-label="copy.title">
      <GcButton unstyled type="button" :class="{ active: review.section === 'files' }" @click="showSection('files')">
        {{ copy.files }} ({{ review.files.length }})
      </GcButton>
      <GcButton unstyled type="button" :class="{ active: review.section === 'comments' }" @click="showSection('comments')">
        {{ copy.comments }}
      </GcButton>
      <GcButton unstyled type="button" :class="{ active: review.section === 'agent' }" data-ui="local-review.agent-tab" @click="showSection('agent')">
        {{ agentCopy.tab }}
      </GcButton>
      <GcButton unstyled type="button" :class="{ active: review.section === 'checks' }" @click="showSection('checks')">
        {{ copy.checks }}
      </GcButton>
    </nav>
    <div v-if="review.section === 'files'" class="local-review-files" data-ui="local-review.files">
      <GcEmptyState v-if="review.files.length === 0" icon="fileDiff" :line="DIFF_COPY.empty" />
      <template v-else>
        <label class="local-review-selector">
          {{ copy.files }}
          <GcSelect :value="selectedPath" @change="selectFile">
            <option v-for="file in review.files" :key="diffFilePath(file) ?? ''" :value="diffFilePath(file) ?? ''">
              {{ diffFilePath(file) }}
            </option>
          </GcSelect>
        </label>
        <article v-if="selectedFile" class="local-review-diff">
          <GcContextMenu :label="selectedPath" :actions="[menuItem('purge-history', HISTORY_PURGE_COPY.action, true)]" @select="selectedPath !== null && historyPurge.open(review.identity.repoPath, [selectedPath])">
            <GcDiffFileHeader :file="selectedFile" />
          </GcContextMenu>
          <GcEmptyState v-if="selectedFile.binary" icon="fileDiff" :line="DIFF_COPY.binary" />
          <GcEmptyState v-else-if="selectedFile.hunks.length === 0" icon="fileDiff" :line="DIFF_COPY.noHunks" />
          <GcVirtualDiff v-else :key="selectedPath ?? ''" :hunks="selectedFile.hunks" :context-key="selectedPath ?? ''" bounded>
            <template #line-affordance="{ line }">
              <GcButton unstyled v-for="suggestion in suggestionsForLine(line)" :key="suggestion.id" type="button"
                class="agent-suggestion-marker" :aria-label="agentCopy.inlineMarker" data-ui="local-review.inline-agent-suggestion"
                @click="showSection('agent')">{{ agentCopy.marker }}</GcButton>
            </template>
          </GcVirtualDiff>
        </article>
      </template>
    </div>
    <div v-else-if="review.section === 'comments'" class="local-review-section" data-ui="local-review.comments">
      <GcEmptyState v-if="!review.threadsLoading && review.threads.length === 0" icon="messageSquare" :line="copy.noComments" />
      <article v-for="thread in review.threads" :key="thread.id" class="local-review-thread" data-ui="local-review.thread">
        <p class="font-mono">{{ thread.anchor.filePath }}:{{ thread.anchor.lineStart }}</p>
        <p v-for="comment in thread.comments" :key="comment.id">
          <strong>{{ comment.author.kind === 'agent' ? `${copy.agentComment}: ${comment.author.name}` : copy.humanComment }}</strong>
          {{ comment.body }}
        </p>
        <div class="local-review-actions">
          <GcTextInput v-model="replies[thread.id]" :placeholder="copy.replyPlaceholder" data-ui="local-review.reply-input" />
          <GcButton data-ui="local-review.reply" @click="reply(thread.id)">{{ copy.reply }}</GcButton>
          <GcButton data-ui="local-review.resolve" @click="resolve(thread.id, !thread.resolved)">
            {{ thread.resolved ? copy.reopen : copy.resolve }}
          </GcButton>
          <GcButton :disabled="revisionPending !== null || review.record?.state !== 'open' || !thread.comments.some(comment => comment.author.kind === 'human')"
            :data-ui="`local-review.revise.${thread.id}`" @click="revise(thread.id)">{{ copy.reviseWithAgent }}</GcButton>
        </div>
      </article>
    </div>
    <div v-else-if="review.section === 'agent'" class="local-review-section" data-ui="local-review.agent">
      <GcButton :disabled="!agentCapable || agentStartUnavailable || agentRunning || review.record?.state !== 'open'" data-ui="local-review.agent-start" @click="startAgentReview">
        {{ agentCopy.start }}
      </GcButton>
      <p v-if="agentUnavailable !== 'repositoryUnavailable'">{{ agentCopy.checkNotice }}</p>
      <GcEmptyState v-if="agentUnavailable !== 'repositoryUnavailable' && !agentLoading && agentReports.length === 0" icon="agents" :line="agentCopy.noReports" />
      <article v-for="report in agentUnavailable === 'repositoryUnavailable' ? [] : agentReports" :key="report.runId" class="local-review-thread" data-ui="local-review.agent-report">
        <strong>{{ agentCopy.apiAudit }}</strong>
        <p>{{ report.apiAudit }}</p>
        <strong>{{ agentCopy.dependencyAudit }}</strong>
        <p>{{ report.dependencyAudit }}</p>
        <strong>{{ agentCopy.pending }}</strong>
        <GcEmptyState v-if="report.suggestions.length === 0" icon="check" :line="agentCopy.noSuggestions" />
        <article v-for="suggestion in report.suggestions" :key="suggestion.id" class="local-review-thread" data-ui="local-review.agent-suggestion">
          <p class="font-mono">{{ suggestion.filePath }}:{{ suggestion.line }}</p>
          <p>{{ suggestion.body }}</p>
          <template v-if="suggestion.replacement !== null">
            <strong>{{ agentCopy.replacement }}</strong>
            <pre>{{ suggestion.replacement }}</pre>
          </template>
          <p v-if="suggestion.state !== 'pending'">{{ agentStateCopy[suggestion.state] }}</p>
          <div v-else-if="suggestion.sourceRevisionOid === review.record?.revision_oid" class="local-review-actions">
            <GcButton :disabled="agentSettling !== null" data-ui="local-review.agent-accept" @click="settleAgentSuggestion(suggestion, true)">{{ agentCopy.accept }}</GcButton>
            <GcButton :disabled="agentSettling !== null" data-ui="local-review.agent-reject" @click="settleAgentSuggestion(suggestion, false)">{{ agentCopy.reject }}</GcButton>
          </div>
        </article>
      </article>
    </div>
    <div v-else class="local-review-section" data-ui="local-review.checks">
      <strong data-ui="local-review.check-status">{{ checkStatus }}</strong>
      <ul v-if="review.checkRun">
        <li v-for="check in review.checkRun.checks" :key="check.name">
          <span>{{ check.name }}</span>
          <span>{{ check.status.kind === 'Passed' ? copy.checkPassed : '' }}</span>
        </li>
      </ul>
      <GcButton :disabled="review.checksLoading" data-ui="local-review.run-checks" @click="localPullRequests.runChecks(tabId)">
        {{ copy.runChecks }}
      </GcButton>
      <div v-if="review.record?.state === 'open'" class="local-review-merge">
        <label>
          {{ copy.targetBranch }}
          <GcTextInput v-model="targetBranch" :placeholder="copy.targetBranchPlaceholder" data-ui="local-review.target-branch" />
        </label>
        <GcButton :disabled="review.mergePending || targetBranch.trim().length === 0" data-ui="local-review.merge" @click="openMerge('merge')">
          {{ copy.merge }}
        </GcButton>
        <GcButton :disabled="review.mergePending || targetBranch.trim().length === 0" data-ui="local-review.squash" @click="openMerge('squash')">
          {{ copy.squash }}
        </GcButton>
      </div>
      <GcDestructiveConfirmation
        v-if="mergeConfirmation"
        :operation="mergeConfirmation"
        :consequence="null"
        :mainline-candidates="[]"
        :selected-mainline-index="null"
        :error="null"
        :pending="review.mergePending"
        @cancel="mergeConfirmation = null"
        @confirm="confirmMerge"
      />
    </div>
  </section>
</template>

<style scoped>
.local-review { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; overflow: hidden; }
.local-review-tabs { display: flex; flex: none; gap: var(--gc-size-14); padding-inline: var(--gc-size-12); border-block: var(--gc-size-1) solid var(--gc-bd); }
.local-review-tabs button { padding: var(--gc-size-8) 0; color: var(--gc-tx3); font-size: var(--gc-size-12); border-bottom: var(--gc-size-2) solid transparent; }
.local-review-tabs button.active { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.local-review-files { display: flex; min-height: 0; flex: 1; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-8); }
.local-review-selector { display: flex; align-items: center; gap: var(--gc-size-8); font-size: var(--gc-size-12); }
.local-review-selector select { min-width: 0; flex: 1; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); padding: var(--gc-size-6); color: var(--gc-tx); font-family: var(--gc-font-mono); }
.local-review-diff { min-height: 0; flex: 1; overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); }
.local-review-section { padding: var(--gc-size-24); color: var(--gc-tx3); font-size: var(--gc-size-13); }
.local-review-section, .local-review-thread { display: grid; gap: var(--gc-size-8); overflow: auto; }
.local-review-section strong { color: var(--gc-tx2); }
.local-review-thread { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-8); }
.local-review-check-report { max-height: var(--gc-size-238); overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; }
.local-review-actions, .local-review-merge { display: flex; align-items: end; gap: var(--gc-size-8); }
.local-review-actions input, .local-review-merge input { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-elev); padding: var(--gc-size-6); color: var(--gc-tx); }
.agent-suggestion-marker { color: var(--gc-ac); font-size: var(--gc-size-12); }
</style>
