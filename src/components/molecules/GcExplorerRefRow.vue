<script setup lang="ts">
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import type { ExplorerWorktree } from '@/composables/useExplorer'
import type { BranchRef } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'

const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string]; createBranch: [sha: string]; checkoutBranch: [target: string]; createWorktree: [branch: string] }>()
const props = withDefaults(defineProps<{ branch: BranchRef; worktrees?: ExplorerWorktree[]; compact?: boolean; repositoryKey?: string | null }>(), { worktrees: () => [], compact: false, repositoryKey: null })

function contextActions() {
  const worktree = props.worktrees[0]
  const remote = props.branch.kind === 'remoteBranch'
  const hasRemoteLink = props.repositoryKey !== null && (remote || props.branch.upstream !== null)
  const unavailableMutation = 'Git mutation is not available from this menu yet.'
  const unavailableIntegration = 'Provider integration is not connected yet.'
  const unavailableView = 'This graph action is not available from this menu yet.'
  const initialActions = remote ? [
    { id: 'checkout', label: `Checkout ${props.branch.fullName}` },
    { id: 'create-worktree', label: `Create worktree from ${props.branch.fullName}` },
    { id: 'create-branch', label: 'Create branch here' },
    { id: 'reset', label: `Reset ${props.branch.name} to this commit`, disabled: true, disabledReason: unavailableMutation },
  ] : [
    { id: 'select', label: 'Select commit' },
    { id: 'copy', label: 'Copy branch name' },
    ...(worktree === undefined ? [] : [{ id: 'open-worktree', label: 'Open worktree' }]),
    { id: 'pull', label: 'Pull (fast-forward if possible)', disabled: true, disabledReason: 'Pull is available from the repository command bar, not this menu.' },
    { id: 'push', label: 'Push', disabled: true, disabledReason: 'Push is available from the repository command bar, not this menu.' },
    { id: 'upstream', label: 'Set Upstream', disabled: true, disabledReason: 'Upstream configuration is not available from this menu yet.' },
    { id: 'create-branch', label: 'Create branch here' },
    { id: 'reset', label: 'Reset branch to this commit', disabled: true, disabledReason: unavailableMutation },
  ]
  return [
    ...initialActions,
    { id: 'separator-remote', label: '', separator: true },
    ...(remote ? [{ id: 'copy', label: 'Copy branch name' }] : []),
    { id: 'separator-commit', label: '', separator: true },
    { id: 'edit-message', label: 'Edit commit message', disabled: true, disabledReason: unavailableMutation },
    { id: 'revert', label: 'Revert commit', disabled: true, disabledReason: unavailableMutation, destructive: true },
    { id: 'recompose', label: 'Recompose commit with AI (Preview)', disabled: true, disabledReason: 'AI commit actions are not connected yet.' },
    { id: 'drop', label: 'Drop commit', disabled: true, disabledReason: unavailableMutation, destructive: true },
    { id: 'move-down', label: 'Move commit down', disabled: true, disabledReason: unavailableMutation },
    { id: 'separator-review', label: '', separator: true },
    { id: 'pull-request', label: remote ? `Start a pull request to ${props.branch.fullName}` : 'Start a pull request', disabled: true, disabledReason: unavailableIntegration },
    { id: 'explain', label: 'Explain Branch Changes (Preview)', disabled: true, disabledReason: 'AI review actions are not connected yet.' },
    ...(remote ? [
      { id: 'view-changes', label: 'View pull request changes', disabled: true, disabledReason: unavailableIntegration },
      { id: 'review', label: 'Review on GitKraken.dev', disabled: true, disabledReason: unavailableIntegration },
      { id: 'view-pr', label: 'View pull request on GitHub.com', disabled: true, disabledReason: unavailableIntegration },
    ] : []),
    { id: 'patch', label: 'Apply patch', disabled: true, disabledReason: unavailableMutation },
    ...(remote ? [{ id: 'delete-remote', label: `Delete ${props.branch.fullName}`, disabled: true, disabledReason: unavailableMutation, destructive: true }] : []),
    ...(!remote ? [{ id: 'rename', label: `Rename ${props.branch.name}`, disabled: true, disabledReason: unavailableMutation }] : []),
    { id: 'separator-copy', label: '', separator: true },
    { id: 'copy-sha', label: 'Copy commit SHA' },
    { id: 'copy-remote-link', label: 'Copy link to branch', disabled: !hasRemoteLink, disabledReason: unavailableIntegration },
    { id: 'separator-view', label: '', separator: true },
    { id: 'hide', label: 'Hide', disabled: true, disabledReason: unavailableView },
    { id: 'pin', label: 'Pin to Left', disabled: true, disabledReason: unavailableView },
    { id: 'solo', label: 'Solo', disabled: true, disabledReason: unavailableView },
    { id: 'compare', label: 'Compare commit against working directory', disabled: true, disabledReason: unavailableView },
    { id: 'separator-tag', label: '', separator: true },
    { id: 'tag', label: 'Create tag here', disabled: true, disabledReason: unavailableMutation },
    { id: 'annotated-tag', label: 'Create annotated tag here', disabled: true, disabledReason: unavailableMutation },
  ]
}

async function chooseContextAction(action: string): Promise<void> {
  if (action === 'select') emit('select', props.branch.targetSha)
  else if (action === 'create-branch') emit('createBranch', props.branch.targetSha)
  else if (action === 'checkout') emit('checkoutBranch', props.branch.fullName)
  else if (action === 'create-worktree') emit('createWorktree', props.branch.fullName)
  else if (action === 'copy') await navigator.clipboard.writeText(props.branch.fullName)
  else if (action === 'copy-sha') await navigator.clipboard.writeText(props.branch.targetSha)
  else if (action === 'copy-remote-link' && props.repositoryKey !== null) {
    const upstream = props.branch.upstream
    const remoteRef = remote ? props.branch.name : upstream?.replace(/^refs\/remotes\//, '') ?? ''
    const separator = remoteRef.indexOf('/')
    if (separator < 1) return
    const remoteName = remoteRef.slice(0, separator)
    const remotes = await commands.listRemotes(props.repositoryKey)
    if (remotes.status === 'ok') {
      const remote = remotes.data.find(entry => entry.name === remoteName)
      if (remote !== undefined) {
        const base = remote.sanitizedUrl.replace(/\.git$/, '').replace(/^git@([^:]+):/, 'https://$1/')
        const branch = remoteRef.slice(separator + 1).split('/').map(encodeURIComponent).join('/')
        await navigator.clipboard.writeText(`${base}/tree/${branch}`)
      }
    }
  }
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
