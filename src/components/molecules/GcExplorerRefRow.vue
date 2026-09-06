<script setup lang="ts">
import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import type { ExplorerWorktree } from '@/composables/useExplorer'
import type { BranchRef } from '@/types/generated/bindings'

withDefaults(defineProps<{ branch: BranchRef; worktrees?: ExplorerWorktree[]; compact?: boolean }>(), { worktrees: () => [], compact: false })
const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string] }>()
</script>

<template>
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
</template>
