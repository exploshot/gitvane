<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { trapTab } from '@/composables/useFocusTrap'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { MODAL_ROOT_SELECTOR } from '@/constants/modal'
import { SWITCHER_COPY as copy, SWITCHER_GEOMETRY as geometry } from '@/constants/repositorySwitchers'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { BranchRef } from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'

const emit = defineEmits<{ switched: [sha: string | null] }>()
const repository = useRepositoryStore()
const recent = useRecentRepositories()
const navigation = useRepositoryNavigation()
const picker = useOpenRepository()
const workspace = useWorkspaceStore()
const active = ref<'repositories' | 'branches' | null>(null)
useBackgroundStatusTask({ kind: 'component-progress', active: () => repository.branchCheckoutPending,
  repoPath: () => repository.repoPath, subject: () => copy.switching,
  failure: () => isSchedulerSaturated(repository.branchCheckoutError) ? null : repository.branchCheckoutError?.message ?? null })
const query = ref('')
const worktreeOpenError = ref<string | null>(null)
const panel = ref<HTMLElement | null>(null)
const search = ref<HTMLInputElement | null>(null)
const repositoryButton = ref<HTMLButtonElement | null>(null)
const branchButton = ref<HTMLButtonElement | null>(null)
const left = ref(0)
const top = ref(0)
const width = ref<number>(geometry.width)
const maxHeight = ref<number>(geometry.maximumHeight)
const panelId = `repository-switcher-${useId()}`
const branchBusy = computed(() => repository.branchCheckoutPending || repository.loadState === 'loading' || picker.opening.value
  || repository.worktreeMutationPending || Object.values(repository.stagingPending).some(Boolean))
const branchLabel = computed(() => repository.loadState === 'error' || repository.branchLoadError !== null ? copy.branchesUnavailable
  : !repository.branchesLoaded ? copy.branches : repository.currentBranch?.name ?? copy.detached)
const repositoryBusy = computed(() => picker.opening.value)
const entries = computed(() => recent.displayRepositories.filter(entry => entry.path.toLocaleLowerCase().includes(query.value.toLocaleLowerCase())))
const branches = computed(() => repository.branchLoadError === null
  ? repository.localBranches.filter(branch => branch.name.toLocaleLowerCase().includes(query.value.toLocaleLowerCase()))
    .sort((a, b) => Number(b.isHead) - Number(a.isHead) || a.name.localeCompare(b.name))
  : [])
const error = computed(() => active.value === 'branches' ? worktreeOpenError.value ?? (isSchedulerSaturated(repository.branchCheckoutError) ? null : repository.branchCheckoutError?.message) ?? (isSchedulerSaturated(repository.branchLoadError) ? null : repository.branchLoadError?.message) : picker.error.value ?? (isSchedulerSaturated(repository.error) ? null : repository.error?.message))
function occupiedPath(branch: BranchRef): string | null {
  if (branch.isHead) return null
  return repository.worktreeRows.find(row => row.worktree.branchName === branch.name && row.worktree.path !== repository.repoPath)?.worktree.path ?? null
}
function removeListeners(): void {
  document.removeEventListener('pointerdown', outside)
  document.removeEventListener('focusin', outside)
  document.removeEventListener('keydown', escape)
  window.removeEventListener('resize', dismiss)
}
function close(restore = false): void {
  const button = active.value === 'repositories' ? repositoryButton.value : branchButton.value
  active.value = null
  removeListeners()
  if (restore && button?.isConnected) button.focus()
}
function dismiss(): void { close() }
function outside(event: Event): void {
  const target = event.target
  if (!(target instanceof Node) || panel.value?.contains(target) || repositoryButton.value?.contains(target) || branchButton.value?.contains(target)) return
  if (target instanceof Element && target.closest(MODAL_ROOT_SELECTOR) !== null) return
  close()
}
function escape(event: KeyboardEvent): void {
  if (event.key !== 'Escape' || event.defaultPrevented) return
  event.preventDefault()
  close(true)
}
async function toggle(kind: 'repositories' | 'branches'): Promise<void> {
  if (active.value === kind) { close(true); return }
  close()
  const button = kind === 'repositories' ? repositoryButton.value : branchButton.value
  if (button === null) return
  const bounds = button.getBoundingClientRect()
  width.value = Math.min(geometry.width, window.innerWidth - geometry.margin * 2)
  left.value = Math.max(geometry.margin, Math.min(bounds.left, window.innerWidth - width.value - geometry.margin))
  top.value = bounds.bottom + geometry.gap
  maxHeight.value = Math.max(0, Math.min(geometry.maximumHeight, window.innerHeight - top.value - geometry.margin))
  query.value = ''
  worktreeOpenError.value = null
  active.value = kind
  document.addEventListener('pointerdown', outside)
  document.addEventListener('focusin', outside)
  document.addEventListener('keydown', escape)
  window.addEventListener('resize', dismiss)
  await nextTick()
  search.value?.focus()
}
function move(event: KeyboardEvent): void {
  if (event.key === 'Tab') { trapTab(panel.value, event); return }
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
  const buttons = [...(panel.value?.querySelectorAll<HTMLButtonElement>('[data-switch-option]:not(:disabled)') ?? [])]
  if (buttons.length === 0) return
  event.preventDefault()
  const index = buttons.findIndex(button => button === document.activeElement)
  const next = index < 0 ? (event.key === 'ArrowDown' ? 0 : buttons.length - 1)
    : (index + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length
  buttons[next]?.focus()
}
async function openPath(path: string): Promise<void> {
  if (repositoryBusy.value) return
  await navigation.openPath(path)
  if (repository.loadState === 'ready') close(true)
}
async function openFolder(): Promise<void> {
  close()
  await picker.openRepository()
}
async function openOccupiedWorktree(occupied: string): Promise<void> {
  if (repository.repoPath === null) return
  worktreeOpenError.value = null
  const failure = await navigation.openWorktree(repository.repoPath, occupied)
  if (failure !== null) { worktreeOpenError.value = failure.message; return }
  close(true)
}
async function chooseBranch(branch: BranchRef): Promise<void> {
  if (branchBusy.value) return
  const occupied = occupiedPath(branch)
  if (occupied !== null) { await openOccupiedWorktree(occupied); return }
  if (branch.isHead) { close(true); return }
  const originatingTabId = workspace.activeTabId
  if (await repository.checkoutBranch(branch.fullName)) {
    if (workspace.activeTabId !== originatingTabId) return
    emit('switched', repository.currentBranch?.targetSha ?? null)
    close(true)
  }
}

onBeforeUnmount(removeListeners)
</script>

<template>
  <div class="repository-switchers">
    <GcTooltip v-slot="{ describedBy }" :text="`${copy.repositories}\n${repository.displayRepositoryPath ?? ''}`">
      <button ref="repositoryButton" type="button" data-ui="repo.switch" :aria-describedby="describedBy" :aria-label="copy.repositories"
        aria-haspopup="dialog" :aria-expanded="active === 'repositories'" :aria-controls="active === 'repositories' ? panelId : undefined"
        :disabled="repositoryBusy" @click="toggle('repositories')">
        <strong>{{ repository.repositoryName === null ? copy.noRepository : repository.repositoryName }}</strong><GcIcon name="chevron" size="tiny" />
      </button>
    </GcTooltip>
    <GcTooltip v-slot="{ describedBy }" :text="`${copy.branches}\n${isSchedulerSaturated(repository.branchLoadError) ? branchLabel : repository.branchLoadError?.message ?? branchLabel}`">
      <button ref="branchButton" type="button" data-ui="branch.switch" class="branch-trigger" :aria-describedby="describedBy" :aria-label="copy.branches"
        aria-haspopup="dialog" :aria-expanded="active === 'branches'" :aria-controls="active === 'branches' ? panelId : undefined"
        :disabled="branchBusy || repository.loadState !== 'ready'" @click="toggle('branches')">
        <GcIcon name="branch" size="branch" /><span>{{ branchLabel }}</span><GcIcon name="chevron" size="tiny" />
      </button>
    </GcTooltip>
    <GcTooltip v-if="repository.branchCheckoutError && !isSchedulerSaturated(repository.branchCheckoutError) && active === null" :text="repository.branchCheckoutError.message">
      <span role="alert" class="switch-error switch-error-summary">{{ repository.branchCheckoutError.message }}</span>
    </GcTooltip>
    <span v-if="picker.error.value && active === null" role="alert">{{ picker.error.value }}</span>
  </div>
  <Teleport to="body">
    <section v-if="active" :id="panelId" ref="panel" class="repository-switch-menu" role="dialog" :aria-label="copy[active]"
      :style="{ left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maxHeight}px` }" @keydown="move">
      <header><b>{{ copy[active] }}</b><input ref="search" v-model="query" type="search" :aria-label="active === 'repositories' ? copy.repositorySearch : copy.branchSearch" :placeholder="active === 'repositories' ? copy.repositorySearch : copy.branchSearch"></header>
      <p v-if="error" role="alert" class="switch-error">{{ error }}</p>
      <div class="switch-options">
        <template v-if="active === 'repositories'">
          <GcTooltip v-for="entry in entries" :key="entry.path" v-slot="{ describedBy }" :text="entry.displayPath">
          <button type="button" :aria-describedby="describedBy" data-switch-option :data-repository-path="entry.path" :disabled="repositoryBusy" @click="openPath(entry.path)">
            <GcIcon name="folder" size="control" /><span><b>{{ entry.displayName }}</b><small>{{ entry.displayPath }}</small></span><em v-if="entry.path === repository.repoPath">{{ copy.current }}</em>
          </button>
          </GcTooltip>
          <p v-if="!entries.length">{{ copy.noRepositories }}</p>
        </template>
        <template v-else>
          <GcTooltip v-for="branch in branches" :key="branch.fullName" v-slot="{ describedBy }" :text="[branch.name, occupiedPath(branch)].filter(Boolean).join('\n')">
          <button type="button" :aria-describedby="describedBy" data-switch-option :data-branch-target="branch.fullName" :disabled="branchBusy" @click="chooseBranch(branch)">
            <GcIcon :name="occupiedPath(branch) ? 'worktree' : 'branch'" size="control" /><span><b>{{ branch.name }}</b><small v-if="occupiedPath(branch)">{{ occupiedPath(branch) }}</small></span>
            <em>{{ branch.isHead ? copy.current : occupiedPath(branch) ? copy.openWorktree : copy.checkout }}</em>
          </button>
          </GcTooltip>
          <p v-if="repository.branchLoadError === null && repository.branchesLoaded && !branches.length">{{ copy.noBranches }}</p>
        </template>
      </div>
      <footer v-if="active === 'repositories'"><button type="button" data-switch-option :disabled="repositoryBusy" @click="openFolder"><GcIcon name="folder" size="control" />{{ copy.open }}</button></footer>
      <footer v-else>{{ repository.branchCheckoutPending ? copy.switching : copy.localOnly }}</footer>
    </section>
  </Teleport>
</template>

<style scoped>
.repository-switchers { display: flex; align-items: center; gap: var(--gc-size-8); min-width: 0; }
.repository-switchers button { display: inline-flex; align-items: center; gap: var(--gc-size-6); padding: var(--gc-size-4); border-radius: var(--gc-size-4); min-width: 0; }
.repository-switchers strong, .branch-trigger span { max-width: var(--gc-size-210); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.branch-trigger { color: var(--gc-teal); }
.repository-switchers button:hover { background: var(--gc-elev); }
.repository-switch-menu { position: fixed; z-index: 900; display: flex; flex-direction: column; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); color: var(--gc-tx); box-shadow: 0 var(--gc-size-8) var(--gc-size-24) var(--gc-shadow); font-size: var(--gc-size-12); overflow: hidden; }
.repository-switch-menu header { display: flex; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.repository-switch-menu input { background: var(--gc-bg); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-6) var(--gc-size-8); width: 100%; }
.switch-options { overflow: auto; min-height: 0; padding: var(--gc-size-4); }
.switch-options button, footer button { width: 100%; display: flex; align-items: center; gap: var(--gc-size-8); text-align: left; padding: var(--gc-size-8); border-radius: var(--gc-size-4); }
.switch-options :deep(.inline-flex) { display: flex; width: 100%; }
.switch-options b, .switch-options small { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.switch-options button span { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.switch-options small { display: block; color: var(--gc-tx2); font-size: var(--gc-size-11); }
.switch-options em { font-size: var(--gc-size-10); color: var(--gc-tx2); font-style: normal; flex-shrink: 0; }
.switch-options button:hover, footer button:hover { background: var(--gc-elev); }
.repository-switch-menu button:focus-visible, .repository-switchers button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.repository-switch-menu button:disabled, .repository-switchers button:disabled { opacity: .5; cursor: wait; }
.repository-switch-menu p, footer { padding: var(--gc-size-8) var(--gc-size-12); }
.repository-switch-menu footer { border-top: var(--gc-size-1) solid var(--gc-bd); color: var(--gc-tx2); }
.switch-error-summary { max-width: var(--gc-size-260); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.switch-error { color: var(--gc-red); }
</style>
