<script setup lang="ts">
import { computed } from 'vue'

import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import type { ExplorerRemote } from '@/composables/useExplorer'
import { useExplorerListKeyboardNavigation } from '@/composables/useExplorerListKeyboardNavigation'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { classifyRemoteProvider, repositoryPathFromSanitizedRemoteUrl } from '@/composables/useRemoteProvider'
import { EXPLORER_COPY, EXPLORER_LIST_MAX_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS, EXPLORER_REF_ROW_HEIGHT_PX } from '@/constants/explorer'
import type { BranchRef, IpcError } from '@/types/generated/bindings'

type RemoteRow = { kind: 'remote'; key: string; name: string; url: string | null } | { kind: 'branch'; key: string; branch: BranchRef }
const props = defineProps<{ remotes: readonly ExplorerRemote[]; error?: IpcError | null }>()
const emit = defineEmits<{ select: [sha: string]; createBranch: [sha: string]; checkoutBranch: [target: string]; createWorktree: [branch: string]; retry: [] }>()
const items = computed<RemoteRow[]>(() => props.remotes.flatMap(remote => [
  { kind: 'remote' as const, key: `remote:${remote.name}`, name: remote.name, url: remote.url },
  ...remote.branches.map(branch => ({ kind: 'branch' as const, key: `ref:${branch.fullName}`, branch })),
]))
function providerLabel(url: string | null): string {
  return classifyRemoteProvider(url).kind === 'github' ? EXPLORER_COPY.providerGitHub : EXPLORER_COPY.providerUnknown
}
function detailLabel(url: string | null): string | null {
  if (url === null) return null
  const { host } = classifyRemoteProvider(url)
  if (host === null) return url
  const path = repositoryPathFromSanitizedRemoteUrl(url)
  return path === null ? host : EXPLORER_COPY.remoteDetails(host, path)
}
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  items, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS,
)
const navigate = useExplorerListKeyboardNavigation(items, containerRef, EXPLORER_REF_ROW_HEIGHT_PX,
  row => row.kind === 'branch' ? row.branch.fullName : null)
</script>

<template>
  <div v-if="error" role="alert" data-ui="explorer-remotes-error" class="break-words px-gc-12 py-gc-4 text-gc-11 text-red">
    <p>{{ EXPLORER_COPY.remoteMetadataError }}</p>
    <p>{{ error.message }}</p>
    <button class="mt-gc-4 underline" data-ui="explorer-remotes-retry" @click="emit('retry')">{{ EXPLORER_COPY.retry }}</button>
  </div>
  <div ref="containerRef" data-ui="explorer-remote-list" class="overflow-y-auto" :style="{ maxHeight: `${EXPLORER_LIST_MAX_HEIGHT_PX}px` }" tabindex="0" @scroll="onScroll" @keydown="navigate">
    <div class="relative" :style="{ height: `${totalHeightPx}px` }">
      <div v-for="(row, index) in visibleItems" :key="row.key" data-virtual-remote-row class="absolute inset-x-0" :style="{ top: `${(range.first + index) * EXPLORER_REF_ROW_HEIGHT_PX}px`, height: `${EXPLORER_REF_ROW_HEIGHT_PX}px` }">
        <div v-if="row.kind === 'remote'" data-ui="explorer-remote-group" class="remote-heading px-gc-12 text-gc-10">
          <p class="truncate text-tx2" :title="row.name">{{ row.name }} · {{ providerLabel(row.url) }}</p>
          <p v-if="detailLabel(row.url) !== null" class="truncate text-tx3" :title="row.url ?? undefined">{{ detailLabel(row.url) }}</p>
        </div>
        <GcExplorerRefRow v-else :branch="row.branch" compact class="h-full" @select="emit('select', $event)" @create-branch="emit('createBranch', $event)" @checkout-branch="emit('checkoutBranch', $event)" @create-worktree="emit('createWorktree', $event)" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.remote-heading { display: flex; flex-direction: column; justify-content: center; height: 100%; line-height: var(--gc-size-12); }
</style>
