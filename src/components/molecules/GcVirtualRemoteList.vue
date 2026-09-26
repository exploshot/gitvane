<script setup lang="ts">
import { computed, nextTick } from 'vue'

import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import type { ExplorerRemote } from '@/composables/useExplorer'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { classifyRemoteProvider } from '@/composables/useRemoteProvider'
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
  return host === null ? url : EXPLORER_COPY.remoteDetails(host, url)
}
const indices = computed(() => new Map(items.value.flatMap((row, index) => row.kind === 'branch' ? [[row.branch.fullName, index] as const] : [])))
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  items, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS,
)

async function navigate(event: KeyboardEvent): Promise<void> {
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
  const container = containerRef.value
  if (container === null) return
  const target = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-ref]') : null
  const current = target?.dataset.ref === undefined ? -1 : indices.value.get(target.dataset.ref) ?? -1
  const forward = event.key === 'ArrowDown' || event.key === 'Home'
  let index = event.key === 'Home' ? 0 : event.key === 'End' ? items.value.length - 1 : current + (forward ? 1 : -1)
  index = Math.max(0, Math.min(items.value.length - 1, index))
  while (items.value[index]?.kind === 'remote') index += forward ? 1 : -1
  const row = items.value[index]
  if (row?.kind !== 'branch') return
  event.preventDefault()
  const top = index * EXPLORER_REF_ROW_HEIGHT_PX
  if (top < container.scrollTop) container.scrollTop = top
  else if (top + EXPLORER_REF_ROW_HEIGHT_PX > container.scrollTop + container.clientHeight) {
    container.scrollTop = top + EXPLORER_REF_ROW_HEIGHT_PX - container.clientHeight
  }
  container.dispatchEvent(new Event('scroll'))
  await nextTick()
  const mounted = [...container.querySelectorAll<HTMLElement>('[data-ref]')].find(element => element.dataset.ref === row.branch.fullName)
  mounted?.querySelector<HTMLButtonElement>('[data-ui="explorer-select-ref"]')?.focus()
}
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
          <p v-if="detailLabel(row.url) !== null" class="truncate text-tx3" :title="detailLabel(row.url) ?? undefined">{{ detailLabel(row.url) }}</p>
        </div>
        <GcExplorerRefRow v-else :branch="row.branch" compact class="h-full" @select="emit('select', $event)" @create-branch="emit('createBranch', $event)" @checkout-branch="emit('checkoutBranch', $event)" @create-worktree="emit('createWorktree', $event)" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.remote-heading { display: flex; flex-direction: column; justify-content: center; height: 100%; line-height: var(--gc-size-12); }
</style>
