<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcDestructiveConfirmation from '@/components/molecules/GcDestructiveConfirmation.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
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
  localCheckStatusCopy,
  localCheckVerdictCopy,
} from '@/constants/localPullRequests'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import type { LocalReviewState } from '@/stores/localPullRequests'
import type { LocalMergeStrategy } from '@/types/generated/bindings'

const props = defineProps<{ review: LocalReviewState; tabId: string }>()
const localPullRequests = useLocalPullRequestsStore()
const shell = useShellStore()
const revisionPending = ref<string | null>(null)
const revisionError = ref<string | null>(null)
const revisionNotice = ref<string | null>(null)
const historyPurge = useHistoryPurgeStore()
const replies = reactive<Record<string, string>>({})
const targetBranch = ref('')
const advanceHeadRef = ref('')
const mergeConfirmation = ref<LocalMergeConfirmationOperation | null>(null)
const selectedFile = computed(() => props.review.files.find((file) => diffFilePath(file) === props.review.selectedPath)
  ?? props.review.files[0] ?? null)
const selectedPath = computed(() => selectedFile.value === null ? null : diffFilePath(selectedFile.value))
const checkStatus = computed(() => localCheckVerdictCopy(props.review.checkVerdict))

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
    revisionError.value = copy.revisionUnavailable
    return
  }
  const humanComments = thread.comments.filter(comment => comment.author.kind === 'human')
  if (humanComments.length === 0) {
    revisionError.value = copy.revisionUnavailable
    return
  }
  const instructions = `${AGENT_RUN_COPY.authorFeedbackInstruction} ${thread.anchor.filePath}:${thread.anchor.lineStart}\n${humanComments.map(comment => comment.body).join('\n')}\n\n${AGENT_RUN_COPY.authorCommitInstruction}`
  if (new TextEncoder().encode(instructions).length > AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES) {
    revisionError.value = copy.revisionUnavailable
    return
  }
  revisionPending.value = threadId
  revisionError.value = null
  revisionNotice.value = null
  try {
    await startAgentRun({
      runId: crypto.randomUUID().replace(AGENT_AUTHOR_RUN_ID_PATTERN, ''),
      repositoryPath: props.review.identity.repoPath,
      kind: 'author',
      taskRef: `${AGENT_AUTHOR_REVISION_PREFIX}${record.id}:${record.revision_oid}:${record.head_oid}`,
      requiredIsolation: 'microVm',
      input: { instructions, contextRefs: [], providerModel: null, accountPin: null },
    })
    revisionNotice.value = copy.revisionStarted
    shell.navigate({ view: 'agents', surface: shell.repositorySurface })
  } catch {
    revisionError.value = copy.revisionFailed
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
}, { immediate: true })
watch(() => props.tabId, () => {
  for (const threadId of Object.keys(replies)) delete replies[threadId]
  targetBranch.value = ''
  advanceHeadRef.value = ''
  mergeConfirmation.value = null
})
</script>

<template>
  <section class="local-review">
    <div v-if="review.record?.state === 'open'" class="local-review-actions" data-ui="local-review.advance">
      <label>{{ copy.advanceHeadLabel }} <input v-model="advanceHeadRef" data-ui="local-review.advance-head-ref"></label>
      <GcButton :disabled="review.advancePending || advanceHeadRef.trim().length === 0" data-ui="local-review.advance-submit" @click="advanceHead">{{ copy.advance }}</GcButton>
      <p v-if="review.advanceError" role="alert">{{ review.advanceError }}</p>
      <p v-if="review.advanceNotice" role="status">{{ review.advanceNotice }}</p>
    </div>
    <nav class="local-review-tabs" :aria-label="copy.title">
      <button type="button" :class="{ active: review.section === 'files' }" @click="showSection('files')">
        {{ copy.files }} ({{ review.files.length }})
      </button>
      <button type="button" :class="{ active: review.section === 'comments' }" @click="showSection('comments')">
        {{ copy.comments }}
      </button>
      <button type="button" :class="{ active: review.section === 'checks' }" @click="showSection('checks')">
        {{ copy.checks }}
      </button>
    </nav>
    <div v-if="review.section === 'files'" class="local-review-files" data-ui="local-review.files">
      <p v-if="review.files.length === 0" class="local-review-empty">{{ DIFF_COPY.empty }}</p>
      <template v-else>
        <label class="local-review-selector">
          {{ copy.files }}
          <select :value="selectedPath" @change="selectFile">
            <option v-for="file in review.files" :key="diffFilePath(file) ?? ''" :value="diffFilePath(file) ?? ''">
              {{ diffFilePath(file) }}
            </option>
          </select>
        </label>
        <article v-if="selectedFile" class="local-review-diff">
          <GcContextMenu :actions="[menuItem('purge-history', HISTORY_PURGE_COPY.action, true)]" @select="selectedPath !== null && historyPurge.open(review.identity.repoPath, [selectedPath])">
            <GcDiffFileHeader :file="selectedFile" />
          </GcContextMenu>
          <p v-if="selectedFile.binary" class="local-review-empty">{{ DIFF_COPY.binary }}</p>
          <p v-else-if="selectedFile.hunks.length === 0" class="local-review-empty">{{ DIFF_COPY.noHunks }}</p>
          <GcVirtualDiff v-else :key="selectedPath ?? ''" :hunks="selectedFile.hunks" :context-key="selectedPath ?? ''" bounded />
        </article>
      </template>
    </div>
    <div v-else-if="review.section === 'comments'" class="local-review-section" data-ui="local-review.comments">
      <pre v-if="review.threadsError" role="alert" data-ui="local-review.comments-refusal">{{ review.threadsError }}</pre>
      <p v-if="revisionError" role="alert" data-ui="local-review.revision-error">{{ revisionError }}</p>
      <p v-if="revisionNotice" role="status" data-ui="local-review.revision-notice">{{ revisionNotice }}</p>
      <p v-if="!review.threadsLoading && review.threads.length === 0">{{ copy.noComments }}</p>
      <article v-for="thread in review.threads" :key="thread.id" class="local-review-thread" data-ui="local-review.thread">
        <p class="font-mono">{{ thread.anchor.filePath }}:{{ thread.anchor.lineStart }}</p>
        <p v-for="comment in thread.comments" :key="comment.id">{{ comment.body }}</p>
        <div class="local-review-actions">
          <input v-model="replies[thread.id]" :placeholder="copy.replyPlaceholder" data-ui="local-review.reply-input">
          <GcButton data-ui="local-review.reply" @click="reply(thread.id)">{{ copy.reply }}</GcButton>
          <GcButton data-ui="local-review.resolve" @click="resolve(thread.id, !thread.resolved)">
            {{ thread.resolved ? copy.reopen : copy.resolve }}
          </GcButton>
          <GcButton :disabled="revisionPending !== null || review.record?.state !== 'open' || !thread.comments.some(comment => comment.author.kind === 'human')"
            :data-ui="`local-review.revise.${thread.id}`" @click="revise(thread.id)">{{ copy.reviseWithAgent }}</GcButton>
        </div>
      </article>
    </div>
    <div v-else class="local-review-section" data-ui="local-review.checks">
      <strong data-ui="local-review.check-status">{{ checkStatus }}</strong>
      <pre v-if="review.checksError" role="alert" data-ui="local-review.checks-refusal">{{ review.checksError }}</pre>
      <ul v-if="review.checkRun">
        <li v-for="check in review.checkRun.checks" :key="check.name">
          <span>{{ check.name }}</span>
          <span>{{ localCheckStatusCopy(check.status) }}</span>
        </li>
      </ul>
      <GcButton :disabled="review.checksLoading" data-ui="local-review.run-checks" @click="localPullRequests.runChecks(tabId)">
        {{ copy.runChecks }}
      </GcButton>
      <div v-if="review.record?.state === 'open'" class="local-review-merge">
        <label>
          {{ copy.targetBranch }}
          <input v-model="targetBranch" :placeholder="copy.targetBranchPlaceholder" data-ui="local-review.target-branch">
        </label>
        <GcButton :disabled="review.mergePending || targetBranch.trim().length === 0" data-ui="local-review.merge" @click="openMerge('merge')">
          {{ copy.merge }}
        </GcButton>
        <GcButton :disabled="review.mergePending || targetBranch.trim().length === 0" data-ui="local-review.squash" @click="openMerge('squash')">
          {{ copy.squash }}
        </GcButton>
      </div>
      <pre v-if="review.mergeError" role="alert" data-ui="local-review.merge-refusal">{{ review.mergeError }}</pre>
      <p v-if="review.mergeNotice" role="status" data-ui="local-review.merge-success">{{ review.mergeNotice }}</p>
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
.local-review-empty, .local-review-section { padding: var(--gc-size-24); color: var(--gc-tx3); font-size: var(--gc-size-13); }
.local-review-section, .local-review-thread { display: grid; gap: var(--gc-size-8); overflow: auto; }
.local-review-section strong { color: var(--gc-tx2); }
.local-review-thread { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-8); }
.local-review-actions, .local-review-merge { display: flex; align-items: end; gap: var(--gc-size-8); }
.local-review-actions input, .local-review-merge input { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-elev); padding: var(--gc-size-6); color: var(--gc-tx); }
</style>
