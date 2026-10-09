<script setup lang="ts">
import { computed, inject, toRef } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import { graphPinFor, toggleGraphPin } from '@/composables/graphPin'
import { graphSeedFilterFor, toggleHiddenGraphRef, toggleSoloGraphRef } from '@/composables/graphSeedFilter'
import { GRAPH_SEED_FILTER } from '@/constants/graphSeedFilter'
import { useRepositoryStore } from '@/stores/repository'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { branchIssueReferences } from '@/composables/issueReferences'
import { BRANCH_DRAG_MARKER, BRANCH_DRAG_MIME } from '@/constants/branchIntegration'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'

import GcButton from '@/components/atoms/GcButton.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcDestructiveConfirmation from '@/components/molecules/GcDestructiveConfirmation.vue'
import type { ExplorerTreeItemAttrs } from '@/composables/explorerTree'
import type { ExplorerDivergence, ExplorerWorktree } from '@/composables/useExplorer'
import { localBranchNameOf } from '@/composables/useBranchTargets'
import { useBranchActions } from '@/composables/useBranchActions'
import { useContextTargetState } from '@/composables/useContextTargetState'
import { useRemoteBranchReview } from '@/composables/useRemoteBranchReview'
import { useStartPullRequest } from '@/composables/useStartPullRequest'
import { BRANCH_ACTION_COPY } from '@/constants/branchActions'
import { EXPLORER_COPY } from '@/constants/explorer'
import {
  CONTEXT_MENU_COPY, conditionalItem, disabledItem, menuItem, menuSeparator,
} from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { HISTORY_ACTION_COPY, RESET_ACTION_IDS, RESET_MODE_BY_ACTION } from '@/constants/historyActions'
import type { BranchRef } from '@/types/generated/bindings'

const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string]; createBranch: [sha: string]; checkoutBranch: [target: string]; createWorktree: [branch: string] }>()
const props = withDefaults(defineProps<{ branch: BranchRef; label?: string | null; worktrees?: ExplorerWorktree[]; divergence?: ExplorerDivergence | null; treeItem?: ExplorerTreeItemAttrs | null }>(), { label: null, worktrees: () => [], divergence: null, treeItem: null })

const repository = useRepositoryStore()
const hover = inject(ISSUE_HOVER_CONTEXT, null)
const linkedIssues = computed(() => hover !== null && (props.branch.kind === 'localBranch' || props.branch.kind === 'remoteBranch')
  ? branchIssueReferences(props.branch, hover.bindings.value, hover.provider.value)
  : [])
const integration = useBranchIntegrationStore()
const trackingDescription = computed(() => props.branch.kind !== 'localBranch'
  ? props.divergence === null ? props.branch.fullName
    : EXPLORER_COPY.branchDescription(props.branch.fullName, EXPLORER_COPY.trackedBy(props.divergence.branch, props.divergence.ahead, props.divergence.behind))
  : EXPLORER_COPY.branchDescription(props.branch.fullName, props.branch.upstream === null
    ? EXPLORER_COPY.noUpstream : EXPLORER_COPY.tracking(props.branch.upstream, props.branch.ahead, props.branch.behind)))
const shownDivergence = computed<Omit<ExplorerDivergence, 'branch'> | null>(() => props.branch.kind === 'localBranch'
  ? props.branch.upstream === null ? null : { ahead: props.branch.ahead, behind: props.branch.behind }
  : props.divergence)

function startIntegration(event: DragEvent): void {
  if (props.branch.kind !== 'localBranch') { event.preventDefault(); return }
  event.stopPropagation()
  event.dataTransfer?.setData(BRANCH_DRAG_MIME, BRANCH_DRAG_MARKER)
  if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move'
  void integration.start(props.branch)
}
function allowIntegration(event: DragEvent): void {
  if (integration.candidate(props.branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
}
function dropIntegration(event: DragEvent): void {
  if (integration.candidate(props.branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
  void integration.drop(props.branch.fullName)
}
const seedFilter = computed(() => graphSeedFilterFor(repository.repoPath))
const { labels, unavailable } = CONTEXT_MENU_COPY
const branchCopy = BRANCH_ACTION_COPY
const actions = useBranchActions(toRef(props, 'branch'))
const targetState = useContextTargetState(
  computed(() => props.branch.targetSha),
  computed(() => props.branch.kind === 'localBranch' ? props.branch.name : null),
  computed(() => repository.repoPath),
)
const remoteReview = useRemoteBranchReview(toRef(props, 'branch'))
const startPullRequest = useStartPullRequest(computed<BranchRef | null>(() => props.branch))
const {
  error, notice, warnings, prompt, resetReason, revertReason, mutationReason, remoteDelete, localDelete, branchRemoval, pending,
} = actions
const {
  state: confirmationState, cancel: cancelConfirmation, confirm: confirmDestructive, selectMainline,
} = actions.confirmation
const promptCopy = computed(() => prompt.value === null ? null : branchCopy.prompts[prompt.value.kind])
const outcomeOpen = computed(() => error.value !== null || notice.value !== null)

function actionItem(reason: string | null, id: string, label: string, destructive = false): ContextMenuAction {
  return conditionalItem(reason === null, id, label, reason ?? unavailable.branchMutation, destructive)
}

function resetActions(): ContextMenuAction[] {
  return [
    actionItem(resetReason.value, RESET_ACTION_IDS.soft, labels.resetCurrentBranchSoft),
    actionItem(resetReason.value, RESET_ACTION_IDS.mixed, labels.resetCurrentBranchMixed),
    actionItem(resetReason.value, RESET_ACTION_IDS.hard, labels.resetCurrentBranchHard, true),
  ]
}

function remoteReviewAction(id: string, label: string): ContextMenuAction {
  if (remoteReview.state.value === 'ready') return menuItem(id, label)
  if (remoteReview.state.value === 'loading') {
    return disabledItem(id, label, unavailable.reviewLoading)
  }
  if (remoteReview.state.value === 'unavailable') {
    return disabledItem(id, label,
      remoteReview.unavailable.value ?? unavailable.remoteNotLinked)
  }
  if (remoteReview.state.value === 'error') {
    return disabledItem(id, label,
      remoteReview.error.value ?? unavailable.remoteNotLinked)
  }
  return disabledItem(id, label, unavailable.remoteNotLinked)
}

function contextActions(): ContextMenuAction[] {
  const worktree = props.worktrees[0]
  const remote = props.branch.kind === 'remoteBranch'
  const checkoutable = localBranchNameOf(props.branch) !== null
  const current = repository.branches.find(branch => branch.kind === 'localBranch' && branch.isHead)
  const integratable = !remote && props.branch.kind === 'localBranch' && current !== undefined && !props.branch.isHead && !integration.pending
  const initialActions: ContextMenuAction[] = remote ? [
    conditionalItem(checkoutable, 'checkout', labels.checkout(props.branch.fullName), unavailable.branchMutation),
    conditionalItem(checkoutable, 'create-worktree', labels.createWorktreeFrom(props.branch.fullName), unavailable.branchMutation),
    menuItem('create-branch', labels.createBranchHere),
    ...resetActions(),
  ] : [
    menuItem('select', labels.selectCommit),
    conditionalItem(props.branch.kind === 'localBranch' && !props.branch.isHead, 'checkout', labels.checkout(props.branch.name), unavailable.branchMutation),
    conditionalItem(checkoutable, 'create-worktree', labels.createWorktreeFrom(props.branch.name), unavailable.branchMutation),
    conditionalItem(integratable, 'merge-into-current', labels.mergeIntoCurrent, unavailable.branchMutation),
    conditionalItem(integratable, 'rebase-current-onto', labels.rebaseCurrentOnto, unavailable.branchMutation),
    menuItem('copy', labels.copyBranchName),
    ...(worktree === undefined ? [] : [menuItem('open-worktree', labels.openWorktree)]),
    actionItem(actions.upstreamReason.value, 'upstream', labels.setUpstream),
    menuItem('create-branch', labels.createBranchHere),
    ...resetActions(),
  ]
  return [
    ...initialActions,
    menuSeparator('separator-remote'),
    ...(remote ? [menuItem('copy', labels.copyBranchName)] : []),
    menuSeparator('separator-commit'),
    actionItem(mutationReason.value ?? targetState.rewriteReason.value, 'edit-message', labels.editCommitMessage),
    actionItem(revertReason.value, 'revert', labels.revertCommit, true),
    actionItem(mutationReason.value ?? targetState.rewriteReason.value, 'drop', labels.dropCommit, true),
    actionItem(mutationReason.value ?? targetState.moveDownReason.value, 'move-down', labels.moveCommitDown),
    menuSeparator('separator-review'),
    conditionalItem(startPullRequest.reason.value === null, 'pull-request',
      remote ? labels.pullRequestTo(props.branch.fullName) : labels.startPullRequest,
      startPullRequest.reason.value ?? unavailable.remoteNotLinked),
    ...(remote ? [
      remoteReviewAction('view-changes', labels.viewPullRequestChanges),
      remoteReviewAction('review', labels.openPullRequestInBrowser),
      remoteReviewAction('view-pr', labels.viewPullRequestOnGitHub),
    ] : []),
    actionItem(mutationReason.value, 'patch', labels.applyPatch),
    ...(remote ? [actionItem(actions.remoteDeleteReason.value, 'delete-remote', labels.deleteRef(props.branch.fullName), true)] : []),
    ...(remote ? [] : [actionItem(mutationReason.value, 'rename', labels.renameRef(props.branch.name))]),
    ...(remote || props.branch.isHead || worktree === undefined ? []
      : [actionItem(mutationReason.value, 'delete-branch', branchCopy.removeLinkedBranch, true)]),
    ...(props.branch.kind === 'localBranch' && !props.branch.isHead && worktree === undefined
      ? [actionItem(mutationReason.value ?? targetState.reason.value
        ?? (targetState.state.value?.branchCheckedOut === true ? unavailable.branchDeleteCheckedOut
          : targetState.state.value?.branchCheckedOut !== false ? unavailable.branchDeleteWorktreeUnavailable : null),
      'delete-local', labels.deleteRef(props.branch.name), true)] : []),
    menuSeparator('separator-copy'),
    menuItem('copy-sha', labels.copyCommitSha),
    menuSeparator('separator-view'),
    menuItem('hide', seedFilter.value?.hiddenRefs.includes(props.branch.fullName) ? GRAPH_SEED_FILTER.show : labels.hide),
    conditionalItem(repository.repoPath !== null, 'pin', graphPinFor(repository.repoPath) === props.branch.fullName ? labels.unpinFromLeft : labels.pinToLeft, unavailable.graphAction),
    menuItem('solo', seedFilter.value?.soloRef === props.branch.fullName ? GRAPH_SEED_FILTER.unsolo : labels.solo),
    menuItem('compare', labels.compareWithWorkingDirectory),
    menuSeparator('separator-tag'),
    actionItem(mutationReason.value, 'tag', labels.createTag),
    actionItem(mutationReason.value, 'annotated-tag', labels.createAnnotatedTag),
  ]
}

async function chooseContextAction(action: string): Promise<void> {
  const worktreeBranch = localBranchNameOf(props.branch)
  if (action === 'hide' && repository.repoPath !== null) toggleHiddenGraphRef(repository.repoPath, props.branch.fullName)
  else if (action === 'solo' && repository.repoPath !== null) toggleSoloGraphRef(repository.repoPath, props.branch.fullName)
  else if (action === 'pin' && repository.repoPath !== null) toggleGraphPin(repository.repoPath, props.branch.fullName)
  else if (action === 'compare') {
    repository.selectUncommitted()
    repository.setDiffTarget({ kind: 'treeToWorkdir', sha: props.branch.targetSha })
    await repository.loadDiff()
  }
  else if (action === 'select') emit('select', props.branch.targetSha)
  else if (action === 'create-branch') emit('createBranch', props.branch.targetSha)
  else if (action === 'checkout') emit('checkoutBranch', props.branch.fullName)
  else if (action === 'merge-into-current') {
    const current = repository.branches.find(branch => branch.kind === 'localBranch' && branch.isHead)
    if (props.branch.kind === 'localBranch' && current !== undefined && !props.branch.isHead) {
      await integration.choose(props.branch, current.fullName, 'merge')
    }
  }
  else if (action === 'rebase-current-onto') {
    const current = repository.branches.find(branch => branch.kind === 'localBranch' && branch.isHead)
    if (props.branch.kind === 'localBranch' && current !== undefined && !props.branch.isHead) {
      await integration.choose(current, props.branch.fullName, 'rebase')
    }
  }
  else if (action === 'create-worktree' && worktreeBranch !== null) emit('createWorktree', worktreeBranch)
  else if (action === 'copy') await navigator.clipboard.writeText(props.branch.fullName)
  else if (action === 'copy-sha') await navigator.clipboard.writeText(props.branch.targetSha)
  else if (action === 'view-pr') remoteReview.openReview()
  else if (action === 'pull-request') {
    await startPullRequest.open()
    if (startPullRequest.error.value !== null) error.value = startPullRequest.error.value
  }
  else if (action === 'view-changes') remoteReview.openReview('files')
  else if (action === 'review') {
    try { await remoteReview.openBrowser() }
    catch (reason: unknown) { error.value = errorMessage(reason, branchCopy.failed) }
  }
  else if (action === 'delete-remote') actions.requestRemoteDelete()
  else if (action === 'delete-local' && targetState.reason.value === null
    && targetState.state.value?.branchCheckedOut === false) actions.requestLocalDelete(targetState.state.value)
  else if (action === 'delete-branch' && props.worktrees[0] !== undefined) {
    await actions.prepareBranchRemoval(props.worktrees[0].row.worktree.path)
  }
  else if (action === 'open-worktree' && props.worktrees[0] !== undefined) emit('inspectWorktree', props.worktrees[0].row.worktree.path)
  else if (action === RESET_ACTION_IDS.soft) actions.resetTo(RESET_MODE_BY_ACTION[RESET_ACTION_IDS.soft])
  else if (action === RESET_ACTION_IDS.mixed) actions.resetTo(RESET_MODE_BY_ACTION[RESET_ACTION_IDS.mixed])
  else if (action === RESET_ACTION_IDS.hard) actions.requestResetHard()
  else if (action === 'revert') actions.requestRevertCommit()
  else if (action === 'drop' && targetState.rewriteReason.value === null) actions.requestDropCommit()
  else if (action === 'move-down' && targetState.moveDownReason.value === null) actions.moveCommitDown()
  else if (action === 'edit-message' && targetState.rewriteReason.value === null) actions.openPrompt('reword')
  else if (action === 'rename') actions.openPrompt('rename')
  else if (action === 'tag') actions.openPrompt('tag')
  else if (action === 'upstream') actions.openPrompt('upstream')
  else if (action === 'annotated-tag') actions.openPrompt('annotatedTag')
  else if (action === 'patch') actions.openPrompt('patch')
}
</script>

<template>
  <GcContextMenu :actions="contextActions()" :label="branch.name" @open="remoteReview.open(); startPullRequest.check(); targetState.inspect()" @close="remoteReview.close(); startPullRequest.close(); targetState.clear()" @select="chooseContextAction">
    <div data-ui="explorer-ref" :data-ref="branch.fullName" :data-valid-drop="integration.validTarget(branch.fullName)"
      :title="integration.targetReason(branch.fullName) ?? undefined"
      :draggable="branch.kind === 'localBranch'" class="explorer-ref-row flex h-full min-w-0 items-center px-gc-4"
      :class="[worktrees.length === 1 ? 'single-worktree' : '', integration.validTarget(branch.fullName) ? 'ring-2 ring-teal' : '']"
      @dragstart="startIntegration" @dragend="integration.end()" @dragover="allowIntegration" @drop="dropIntegration">
      <GcTooltip v-slot="{ describedBy }" :text="trackingDescription" trigger-class="h-full min-w-0 flex-1">
      <GcExplorerAction
        v-bind="treeItem ?? {}"
        :label="label ?? branch.name"
        fill
        class="min-w-0 flex-1"
        :class="branch.isHead ? 'current-branch-action font-semibold' : ''"
        :icon="branch.kind === 'tag' ? 'tag' : branch.kind === 'remoteBranch' ? 'remote' : 'branch'"
        :active="branch.isHead"
        :aria-current="branch.isHead ? 'true' : undefined"
        :aria-label="trackingDescription"
        :aria-describedby="describedBy"
        data-ui="explorer-select-ref"
        data-tree-focus
        @click="emit('select', branch.targetSha)"
      >
        <GcAheadBehind v-if="shownDivergence !== null" :ahead="shownDivergence.ahead" :behind="shownDivergence.behind" aria-hidden="true" />
      </GcExplorerAction>
      </GcTooltip>
      <GcIssueText v-for="reference in linkedIssues" :key="`${reference.start}:${reference.end}`" :text="branch.name.slice(reference.start, reference.end)" :reference="reference" class="shrink-0" />
      <div v-if="worktrees.length > 0" class="flex shrink-0 gap-gc-2">
        <GcExplorerWorktreeBadge
          v-for="tree in worktrees"
          :key="tree.row.worktree.path"
          :path="tree.row.worktree.path"
          :dirty-count="tree.dirtyCount"
          :unloaded="tree.row.state === null && tree.row.error === null"
          @inspect="emit('inspectWorktree', $event)"
        />
      </div>
    </div>
    <GcDestructiveConfirmation
      v-if="remoteDelete !== null"
      :operation="remoteDelete"
      :consequence="null"
      :mainline-candidates="[]"
      :selected-mainline-index="null"
      :error="null"
      :pending="pending"
      @cancel="actions.cancelRemoteDelete()"
      @confirm="actions.confirmRemoteDelete()"
    />
    <GcDestructiveConfirmation
      v-if="localDelete !== null"
      :operation="{ kind: 'deleteLocalBranch', branchName: localDelete.branchName, merged: localDelete.merged }"
      :consequence="null"
      :mainline-candidates="[]"
      :selected-mainline-index="null"
      :error="error === null ? null : { code: 'ipc', message: error }"
      :pending="pending"
      @cancel="actions.cancelLocalDelete()"
      @confirm="actions.confirmLocalDelete()"
    />
    <GcModal v-if="branchRemoval !== null" open :title="branchCopy.removeLinkedBranchTitle" @close="actions.cancelBranchRemoval()">
      <div class="flex flex-col gap-gc-8">
        <p>{{ branchCopy.removeLinkedBranchBody(branchRemoval.request.branchName, branchRemoval.worktreePath) }}</p>
        <div class="flex gap-gc-8">
          <GcButton :disabled="pending" @click="actions.cancelBranchRemoval()">{{ HISTORY_ACTION_COPY.cancel }}</GcButton>
          <GcButton variant="primary" :disabled="pending" data-ui="branch-action.confirm-removal" @click="actions.confirmBranchRemoval()">{{ branchCopy.removeLinkedBranchConfirm }}</GcButton>
        </div>
      </div>
    </GcModal>
    <GcDestructiveConfirmation
      v-if="confirmationState !== null"
      :operation="confirmationState.operation"
      :consequence="confirmationState.consequence"
      :mainline-candidates="confirmationState.mainlineCandidates"
      :selected-mainline-index="confirmationState.selectedMainlineIndex"
      :error="confirmationState.error"
      :pending="confirmationState.pending"
      @cancel="cancelConfirmation()"
      @update:selected-mainline-index="selectMainline($event)"
      @confirm="confirmDestructive()"
    />
    <GcModal
      v-if="prompt !== null && promptCopy !== null"
      open
      :title="promptCopy.title"
      @close="actions.cancelPrompt()"
    >
      <form data-ui="branch-action.form" class="flex flex-col gap-gc-8" @submit.prevent="actions.submitPrompt()">
        <label class="flex flex-col gap-gc-4 text-gc-12 text-tx">
          {{ promptCopy.field }}
          <select v-if="prompt.kind === 'upstream'" v-model="prompt.text" data-ui="branch-action.value"
            class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-tx">
            <option disabled value="">{{ branchCopy.chooseUpstream }}</option>
            <option v-for="target in actions.upstreamTargets.value" :key="target.fullName" :value="target.fullName">{{ target.fullName }}</option>
          </select>
          <textarea
            v-else-if="promptCopy.multiline"
            v-model="prompt.text"
            data-ui="branch-action.value"
            rows="6"
            class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 font-mono text-tx focus-visible:outline-ac"
          />
          <input
            v-else
            v-model="prompt.text"
            data-ui="branch-action.value"
            class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-tx focus-visible:outline-ac"
          >
        </label>
        <label v-if="promptCopy.annotationField !== null" class="flex flex-col gap-gc-4 text-gc-12 text-tx">
          {{ promptCopy.annotationField }}
          <textarea
            v-model="prompt.annotation"
            data-ui="branch-action.annotation"
            rows="4"
            class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-tx focus-visible:outline-ac"
          />
        </label>
        <p v-if="prompt.kind === 'upstream' && prompt.text" data-ui="branch-action.confirmation">
          {{ branchCopy.upstreamConfirmation(branch.fullName, prompt.text) }}
        </p>
        <div class="flex gap-gc-8">
          <GcButton data-ui="branch-action.cancel" @click="actions.cancelPrompt()">{{ HISTORY_ACTION_COPY.cancel }}</GcButton>
          <GcButton type="submit" variant="primary" data-ui="branch-action.submit">{{ promptCopy.submit }}</GcButton>
        </div>
      </form>
    </GcModal>
    <p v-if="error !== null && !outcomeOpen" role="alert" data-ui="branch-action.error" class="text-gc-13 text-red">{{ error }}</p>
    <GcModal v-if="outcomeOpen" open :title="branchCopy.outcomeTitle" @close="actions.dismissOutcome()">
      <div class="flex flex-col gap-gc-8">
        <p v-if="error !== null" role="alert" data-ui="branch-action.error" class="text-gc-13 text-red">{{ error }}</p>
        <p v-if="notice !== null" role="status" data-ui="branch-action.notice" class="text-gc-13 text-tx">{{ notice }}</p>
        <p v-for="warning in warnings" :key="warning" role="status" data-ui="branch-action.warning" class="text-gc-13 text-tx">{{ warning }}</p>
        <GcButton data-ui="branch-action.close" @click="actions.dismissOutcome()">{{ HISTORY_ACTION_COPY.close }}</GcButton>
      </div>
    </GcModal>
  </GcContextMenu>
</template>

<style scoped>
.explorer-ref-row { container-type: inline-size; width: 100%; }
.single-worktree { container-name: explorer-ref; }
.current-branch-action { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-teal); }
</style>
