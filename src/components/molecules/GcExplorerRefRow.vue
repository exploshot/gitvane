<script setup lang="ts">
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import type { ExplorerWorktree } from '@/composables/useExplorer'
import { localBranchNameOf } from '@/composables/useBranchTargets'
import {
  CONTEXT_MENU_COPY, conditionalItem, disabledItem, menuItem, menuSeparator,
} from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import type { BranchRef } from '@/types/generated/bindings'

const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string]; createBranch: [sha: string]; checkoutBranch: [target: string]; createWorktree: [branch: string] }>()
const props = withDefaults(defineProps<{ branch: BranchRef; worktrees?: ExplorerWorktree[]; compact?: boolean }>(), { worktrees: () => [], compact: false })

const { labels, unavailable } = CONTEXT_MENU_COPY

function contextActions(): ContextMenuAction[] {
  const worktree = props.worktrees[0]
  const remote = props.branch.kind === 'remoteBranch'
  const checkoutable = localBranchNameOf(props.branch) !== null
  const initialActions: ContextMenuAction[] = remote ? [
    conditionalItem(checkoutable, 'checkout', labels.checkout(props.branch.fullName), unavailable.branchMutation),
    conditionalItem(checkoutable, 'create-worktree', labels.createWorktreeFrom(props.branch.fullName), unavailable.branchMutation),
    menuItem('create-branch', labels.createBranchHere),
    disabledItem('reset', labels.resetRef(props.branch.name), unavailable.branchMutation),
  ] : [
    menuItem('select', labels.selectCommit),
    menuItem('copy', labels.copyBranchName),
    ...(worktree === undefined ? [] : [menuItem('open-worktree', labels.openWorktree)]),
    disabledItem('pull', labels.pull, unavailable.pullFromMenu),
    disabledItem('push', labels.push, unavailable.pushFromMenu),
    disabledItem('upstream', labels.setUpstream, unavailable.upstream),
    menuItem('create-branch', labels.createBranchHere),
    disabledItem('reset', labels.resetBranch, unavailable.branchMutation),
  ]
  return [
    ...initialActions,
    menuSeparator('separator-remote'),
    ...(remote ? [menuItem('copy', labels.copyBranchName)] : []),
    menuSeparator('separator-commit'),
    disabledItem('edit-message', labels.editCommitMessage, unavailable.branchMutation),
    disabledItem('revert', labels.revertCommit, unavailable.branchMutation, true),
    disabledItem('recompose', labels.recomposeCommit, unavailable.aiCommit),
    disabledItem('drop', labels.dropCommit, unavailable.branchMutation, true),
    disabledItem('move-down', labels.moveCommitDown, unavailable.branchMutation),
    menuSeparator('separator-review'),
    disabledItem('pull-request', remote ? labels.pullRequestTo(props.branch.fullName) : labels.startPullRequest, unavailable.providerIntegration),
    disabledItem('explain', labels.explainBranchChanges, unavailable.aiReview),
    ...(remote ? [
      disabledItem('view-changes', labels.viewPullRequestChanges, unavailable.providerIntegration),
      disabledItem('review', labels.reviewOnGitKraken, unavailable.providerIntegration),
      disabledItem('view-pr', labels.viewPullRequestOnGitHub, unavailable.providerIntegration),
    ] : []),
    disabledItem('patch', labels.applyPatch, unavailable.branchMutation),
    ...(remote ? [disabledItem('delete-remote', labels.deleteRef(props.branch.fullName), unavailable.branchMutation, true)] : []),
    ...(remote ? [] : [disabledItem('rename', labels.renameRef(props.branch.name), unavailable.branchMutation)]),
    menuSeparator('separator-copy'),
    menuItem('copy-sha', labels.copyCommitSha),
    // Parked; enable or delete in Phase 2. See NGG-245.
    disabledItem('copy-remote-link', labels.copyBranchLink, unavailable.providerLinks),
    menuSeparator('separator-view'),
    disabledItem('hide', labels.hide, unavailable.graphAction),
    disabledItem('pin', labels.pinToLeft, unavailable.graphAction),
    disabledItem('solo', labels.solo, unavailable.graphAction),
    disabledItem('compare', labels.compareWithWorkingDirectory, unavailable.graphAction),
    menuSeparator('separator-tag'),
    disabledItem('tag', labels.createTag, unavailable.branchMutation),
    disabledItem('annotated-tag', labels.createAnnotatedTag, unavailable.branchMutation),
  ]
}

async function chooseContextAction(action: string): Promise<void> {
  const worktreeBranch = localBranchNameOf(props.branch)
  if (action === 'select') emit('select', props.branch.targetSha)
  else if (action === 'create-branch') emit('createBranch', props.branch.targetSha)
  else if (action === 'checkout') emit('checkoutBranch', props.branch.fullName)
  else if (action === 'create-worktree' && worktreeBranch !== null) emit('createWorktree', worktreeBranch)
  else if (action === 'copy') await navigator.clipboard.writeText(props.branch.fullName)
  else if (action === 'copy-sha') await navigator.clipboard.writeText(props.branch.targetSha)
  else if (action === 'open-worktree' && props.worktrees[0] !== undefined) emit('inspectWorktree', props.worktrees[0].row.worktree.path)
}
</script>

<template>
  <GcContextMenu :actions="contextActions()" @select="chooseContextAction">
    <div data-ui="explorer-ref" :data-ref="branch.fullName" class="min-w-0 px-gc-4" :class="compact ? 'flex h-full items-center' : ''">
      <GcExplorerAction
        :label="branch.name"
        :class="compact ? 'min-w-0 flex-1' : ''"
        :style="compact ? { height: '100%' } : undefined"
        :icon="branch.kind === 'tag' ? 'tag' : branch.kind === 'remoteBranch' ? 'remote' : 'branch'"
        :active="branch.isHead"
        :aria-current="branch.isHead ? 'true' : undefined"
        data-ui="explorer-select-ref"
        @click="emit('select', branch.targetSha)"
      >
        <GcAheadBehind v-if="branch.kind === 'localBranch'" :ahead="branch.ahead" :behind="branch.behind" />
      </GcExplorerAction>
      <div v-if="worktrees.length > 0" class="flex gap-gc-2" :class="compact ? 'shrink-0' : 'flex-wrap pl-gc-22'">
        <GcExplorerWorktreeBadge
          v-for="tree in worktrees"
          :key="tree.row.worktree.path"
          :path="tree.row.worktree.path"
          :dirty-count="tree.dirtyCount"
          :compact="compact"
          :unloaded="tree.row.state === null && tree.row.error === null"
          @inspect="emit('inspectWorktree', $event)"
        />
      </div>
    </div>
  </GcContextMenu>
</template>
