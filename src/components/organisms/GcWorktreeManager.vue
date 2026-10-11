<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcDestructiveConfirmation from '@/components/molecules/GcDestructiveConfirmation.vue'
import GcWorktreeConfirmation from '@/components/molecules/GcWorktreeConfirmation.vue'
import GcWorktreeStatus from '@/components/molecules/GcWorktreeStatus.vue'
import GcRemoteWorkerPanel from '@/components/molecules/GcRemoteWorkerPanel.vue'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { AGENT_LEASE_COPY, formatLeaseRemaining, isStoppableAgentLease, leaseStatusTone } from '@/constants/agentWorktreeLease'
import { CONTEXT_MENU_COPY, conditionalItem } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { WORKTREE_COPY, WORKTREE_UNAVAILABLE_REASON_COPY } from '@/constants/worktrees'
import { useClock } from '@/composables/useClock'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useRepositoryStore } from '@/stores/repository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useWorktreeActions } from '@/composables/useWorktreeActions'
import { retainOpenWorktreeTabs } from '@/utils/worktreeLoadCache'
import type { TabId } from '@/stores/workspace'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { AgentWorktreeLease, IpcError } from '@/types/generated/bindings'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { isSchedulerSaturated } from '@/utils/ipcError'


const store = useRepositoryStore()
const remoteConnections = useRemoteConnectionsStore()
const props = withDefaults(defineProps<{ initialBranch?: string }>(), { initialBranch: '' })
const navigation = useRepositoryNavigation()
const {
  repoPath, loadState, loadGeneration, worktreeDraft, worktreeRows, worktreeLoadState, worktreeError,
  worktreeMutationPending, worktreeConfirmation, agentWorktreeLeases, agentWorktreeLeasesUnavailable,
} = storeToRefs(store)
useBackgroundStatusTask({
  kind: 'component-progress', active: () => worktreeLoadState.value === 'loading' && repoPath.value !== null,
  repoPath: () => repoPath.value, subject: () => WORKTREE_COPY.loading,
  failure: () => isSchedulerSaturated(worktreeError.value) ? null : worktreeError.value?.message ?? null,
})
const actions = useWorktreeActions()
const {
  pending: actionPending, actionError, notice: actionNotice, partialRemoval,
} = actions
const {
  state: confirmationState, cancel: cancelConfirmation, confirm: confirmRemoval, selectMainline,
} = actions.confirmation
const repositoryReady = computed(() => repoPath.value !== null && loadState.value === 'ready')
const busy = computed(() => worktreeLoadState.value === 'loading' || worktreeMutationPending.value
  || actionPending.value || confirmationState.value !== null)
const canPrune = computed(() => repositoryReady.value && worktreeRows.value.some((row) => row.worktree.prunable))
const { unavailable: menuUnavailable, labels: menuLabels } = CONTEXT_MENU_COPY

const clock = useClock()
const leaseByWorktreePath = computed(() => new Map(
  agentWorktreeLeases.value.map((lease) => [lease.worktreePath, lease]),
))
const rowsWithLease = computed(() => (repositoryReady.value ? worktreeRows.value : []).map((row) => {
  const lease = leaseByWorktreePath.value.get(row.worktree.path) ?? null
  const blockedReason = lease !== null ? AGENT_LEASE_COPY.mutationBlocked
    : agentWorktreeLeasesUnavailable.value ? AGENT_LEASE_COPY.leaseStatusUnknown
    : null
  return { row, lease, blockedReason }
}))
const leaseExpiryByLeaseId = computed(() => {
  const anchor = Date.now()
  const map = new Map<string, number>()
  for (const lease of agentWorktreeLeases.value) map.set(lease.leaseId, anchor + lease.remainingMs)
  return map
})
function remainingLabel(lease: AgentWorktreeLease): string {
  const expiresAt = leaseExpiryByLeaseId.value.get(lease.leaseId)
  return formatLeaseRemaining(expiresAt === undefined ? 0 : Math.max(0, expiresAt - clock.value))
}

function worktreeActions(row: WorktreeRow, blockedReason: string | null): ContextMenuAction[] {
  if (!repositoryReady.value || row.worktree.unavailableReason != null) return []
  const removable = !row.worktree.locked && canPrepareRemoval(row) && blockedReason === null
  const branchName = row.worktree.branchName
  const removalReason = blockedReason ?? (busy.value ? menuUnavailable.worktreeBusy : menuUnavailable.worktreeRemoval)
  return [
    conditionalItem(!busy.value, 'open', WORKTREE_COPY.open, menuUnavailable.worktreeBusy),
    conditionalItem(!busy.value && removable, 'remove', WORKTREE_COPY.remove, removalReason, true),
    conditionalItem(!busy.value && blockedReason === null, row.worktree.locked ? 'unlock' : 'lock',
      row.worktree.locked ? WORKTREE_COPY.unlock : menuLabels.lockWorktree,
      blockedReason ?? menuUnavailable.worktreeBusy),
    conditionalItem(!busy.value && removable && branchName !== null, 'remove-with-branch', menuLabels.removeWorktreeAndBranch,
      blockedReason ?? (busy.value ? menuUnavailable.worktreeBusy : !removable ? menuUnavailable.worktreeRemoval : WORKTREE_COPY.noBranch), true),
  ]
}
function canPrepareRemoval(row: WorktreeRow): boolean {
  return repositoryReady.value && row.worktree.unavailableReason == null && row.worktree.path !== repoPath.value
    && (row.state === null ? row.error === null : !row.state.isCurrent)
}
const worktreeOpenError = ref<IpcError | null>(null)
watch(() => [store.activeTabId, repoPath.value] as const, () => {
  worktreeOpenError.value = null
})
const loadedGeneration = new Map<TabId, number>()
watch(() => [store.activeTabId, Object.keys(store.tabStates)] as const, ([activeTabId, parkedTabIds]) => {
  const openTabIds = activeTabId === null
    ? [...parkedTabIds, UNATTACHED_TAB_KEY]
    : [...parkedTabIds, activeTabId]
  retainOpenWorktreeTabs(loadedGeneration, openTabIds)
}, { immediate: true })
watch(() => props.initialBranch, branch => { if (branch.trim()) store.setWorktreeDraftBranch(branch) }, { immediate: true })

function refreshWorktrees(): void {
  if (!repositoryReady.value) return
  void store.loadWorktrees()
  void store.loadAgentWorktreeLeases()
}

// NGG-150: a tab switch alone must not re-trigger a load.
watch(
  () => ({ tabId: store.activeTabId, path: repoPath.value, generation: loadGeneration.value,
    state: loadState.value, checkoutPending: store.branchCheckoutPending }),
  ({ tabId, generation, checkoutPending }, previous) => {
    const key = tabId ?? UNATTACHED_TAB_KEY
    if (!repositoryReady.value) {
      loadedGeneration.delete(key)
      return
    }
    if (checkoutPending) return
    if (loadedGeneration.get(key) === generation) return
    loadedGeneration.set(key, generation)
    if (store.checkoutWorktreeListGeneration === generation || (previous?.checkoutPending && worktreeLoadState.value !== 'idle')) {
      if (worktreeLoadState.value === 'ready') void store.loadAgentWorktreeLeases()
      return
    }
    refreshWorktrees()
  },
  { immediate: true },
)

async function createWorktree(): Promise<void> {
  if (!repositoryReady.value) return
  const scope = store.activeTabId
  const { name, path, branch } = worktreeDraft.value
  if (await store.addWorktree(name, path, branch, scope)) store.resetWorktreeDraft(scope)
}

async function chooseWorktreeAction(action: string, row: WorktreeRow): Promise<void> {
  if (!repositoryReady.value || row.worktree.unavailableReason != null) return
  const path = row.worktree.path
  const branchName = row.worktree.branchName
  if (action === 'open') {
    const tabId = store.activeTabId
    const parentRepoPath = repoPath.value
    worktreeOpenError.value = null
    if (parentRepoPath !== null) {
      const failure = await navigation.openWorktree(parentRepoPath, path)
      if (store.activeTabId === tabId && repoPath.value === parentRepoPath) {
        worktreeOpenError.value = failure
      }
    }
  }
  else if (action === 'remove') await store.prepareWorktreeRemoval(path)
  else if (action === 'lock') await actions.setLock(path, true)
  else if (action === 'unlock') await actions.setLock(path, false)
  else if (action === 'remove-with-branch' && branchName !== null) actions.requestRemovalWithBranch(path, branchName)
}

function requestBreakLease(leaseId: string): void {
  if (!repositoryReady.value) return
  store.requestBreakAgentWorktreeLease(leaseId)
}
</script>

<template>
  <GcCard>
    <section :aria-label="WORKTREE_COPY.heading" :aria-busy="busy" data-ui="worktree-manager" class="flex flex-col gap-gc-12 p-gc-14 font-sans text-gc-13 text-tx">
      <div class="flex flex-wrap items-center justify-between gap-gc-8">
        <GcSectionLabel :label="WORKTREE_COPY.heading" />
        <GcButton :disabled="!repositoryReady || busy" @click="refreshWorktrees()">
          {{ WORKTREE_COPY.refresh }}
        </GcButton>
      </div>
      <p v-if="repoPath === null" class="text-tx3">{{ WORKTREE_COPY.idle }}</p>
      <p v-else-if="loadState === 'error'" role="status" class="text-tx3">{{ WORKTREE_COPY.repositoryUnavailable }}</p>
      <p v-else-if="!repositoryReady" role="status" class="text-tx3">{{ WORKTREE_COPY.repositoryLoading }}</p>
      <template v-else>
        <form class="flex flex-col gap-gc-8" @submit.prevent="createWorktree">
          <label class="flex flex-col gap-gc-4">
            {{ WORKTREE_COPY.name }}
            <input v-model="worktreeDraft.name" name="worktreeName" :disabled="busy" class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-tx focus-visible:outline-ac">
          </label>
          <label class="flex flex-col gap-gc-4">
            {{ WORKTREE_COPY.path }}
            <input v-model="worktreeDraft.path" name="worktreePath" :disabled="busy" class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-tx focus-visible:outline-ac">
          </label>
          <label class="flex flex-col gap-gc-4">
            {{ WORKTREE_COPY.branch }}
            <input v-model="worktreeDraft.branch" name="worktreeBranch" :disabled="busy" class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-tx focus-visible:outline-ac">
          </label>
          <GcButton type="submit" variant="primary" :disabled="busy || worktreeConfirmation !== null">
            {{ WORKTREE_COPY.add }}
          </GcButton>
        </form>
        <div v-if="worktreeError && !isSchedulerSaturated(worktreeError)" role="alert" class="text-red">
          <p>{{ worktreeError.message }}</p>
        </div>
        <div v-if="actionError && !isSchedulerSaturated(actionError)" role="alert" data-ui="worktree-action.error" class="text-red">
          <p>{{ actionError.message }}</p>
        </div>
        <div v-if="worktreeOpenError && !isSchedulerSaturated(worktreeOpenError)" role="alert" data-ui="worktree-open.error" class="text-red">
          <p>{{ worktreeOpenError.message }}</p>
        </div>
        <div v-if="partialRemoval" role="alert" data-ui="worktree-action.partial" class="text-amber">
          <p>{{ WORKTREE_COPY.branchSurvives(partialRemoval.worktreePath, partialRemoval.branchName) }}</p>
          <p>{{ partialRemoval.message }}</p>
          <GcButton data-ui="worktree-action.dismiss" @click="actions.dismissOutcome()">{{ WORKTREE_COPY.dismiss }}</GcButton>
        </div>
        <p v-if="actionNotice" role="status" data-ui="worktree-action.notice" class="text-tx2">{{ actionNotice }}</p>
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
          @confirm="confirmRemoval()"
        />
        <GcWorktreeConfirmation
          v-if="worktreeConfirmation"
          :confirmation="worktreeConfirmation"
          :busy="busy"
          @cancel="store.cancelWorktreeConfirmation()"
          @confirm="store.confirmWorktreeMutation()"
        />
        <template v-if="worktreeLoadState === 'ready'">
          <GcButton :disabled="busy || !canPrune" @click="store.requestWorktreePrune()">{{ WORKTREE_COPY.prune }}</GcButton>
          <p v-if="worktreeRows.length === 0" class="text-tx3">{{ WORKTREE_COPY.empty }}</p>
          <ul v-else class="flex flex-col gap-gc-12">
            <GcContextMenu v-for="entry in rowsWithLease" :key="entry.row.worktree.path" as="li" :label="entry.row.worktree.path"
              :actions="worktreeActions(entry.row, entry.blockedReason)" @select="chooseWorktreeAction($event, entry.row)">
              <div
                :data-worktree-path="entry.row.worktree.path"
                :data-current="entry.row.state?.isCurrent === true"
                :data-worktree-leased="entry.lease !== null"
                class="overflow-hidden rounded-gc-8 border"
                :class="entry.row.state?.isCurrent ? 'border-ac bg-acbg' : 'border-bd bg-panel'"
              >
              <div class="flex flex-col gap-gc-8 p-gc-12">
                <p class="break-all font-mono">{{ visibleRepositoryText(entry.row.worktree.path) }}</p>
                <p v-if="entry.row.worktree.unavailableReason == null" class="break-all text-tx2">{{ entry.row.worktree.branchName === null ? WORKTREE_COPY.detached : entry.row.worktree.branchName }}</p>
                <p v-if="entry.row.worktree.unavailableReason == null" class="break-all font-mono text-gc-11 text-tx3">{{ entry.row.worktree.headOid === null ? WORKTREE_COPY.unborn : entry.row.worktree.headOid }}</p>
                <div class="flex flex-wrap gap-gc-6">
                  <GcStatusPill v-if="entry.row.state?.isCurrent" tone="passed" :label="WORKTREE_COPY.current" data-worktree-state="current" />
                  <GcStatusPill v-if="entry.row.worktree.locked" tone="neutral" :label="WORKTREE_COPY.locked" data-worktree-state="locked" />
                  <GcStatusPill v-if="entry.row.worktree.prunable" tone="neutral" :label="WORKTREE_COPY.prunable" data-worktree-state="prunable" />
                  <GcStatusPill v-if="entry.row.worktree.unavailableReason != null" tone="failed" :label="WORKTREE_COPY.unavailable" data-worktree-state="unavailable" />
                </div>
                <p v-if="entry.row.worktree.unavailableReason != null" role="status" class="text-red">{{ WORKTREE_UNAVAILABLE_REASON_COPY[entry.row.worktree.unavailableReason] }}</p>
                <div v-if="entry.lease !== null" data-ui="worktree-lease-badge" :data-lease-status="entry.lease.status" class="flex flex-col gap-gc-4 rounded-gc-8 border border-ac bg-acbg p-gc-8">
                  <GcStatusPill :tone="leaseStatusTone(entry.lease.status)" :label="AGENT_LEASE_COPY.statusTag(entry.lease.status)" data-worktree-state="leased" />
                  <p data-ui="worktree-lease-owner" class="text-gc-11 text-tx2">{{ AGENT_LEASE_COPY.owner(entry.lease.owner) }}</p>
                  <p data-ui="worktree-lease-task" class="text-gc-11 text-tx2">{{ AGENT_LEASE_COPY.task(entry.lease.taskId) }}</p>
                  <p data-ui="worktree-lease-remaining" class="text-gc-11 text-tx2">{{ AGENT_LEASE_COPY.remaining(remainingLabel(entry.lease)) }}</p>
                  <GcButton v-if="entry.row.worktree.unavailableReason == null" data-worktree-break-lease :disabled="busy || !isStoppableAgentLease(entry.lease.status)" @click="requestBreakLease(entry.lease.leaseId)">
                    {{ AGENT_LEASE_COPY.breakLease }}
                  </GcButton>
                </div>
                <GcRemoteWorkerPanel v-if="repoPath !== null && remoteConnections.recordFor(repoPath) !== null && entry.row.state?.isCurrent === true"
                  :endpoint="repoPath" :worktree-path="entry.row.worktree.path" :blocked="entry.blockedReason !== null || busy" />
                <GcTooltip v-if="entry.blockedReason !== null && canPrepareRemoval(entry.row)"
                  v-slot="{ describedBy }" :text="entry.blockedReason">
                  <GcButton data-worktree-remove disabled :aria-describedby="describedBy">{{ WORKTREE_COPY.remove }}</GcButton>
                </GcTooltip>
                <GcButton
                  v-else-if="canPrepareRemoval(entry.row)"
                  data-worktree-remove
                  :disabled="busy || entry.row.worktree.locked || entry.row.state?.worktree.locked === true"
                  @click="store.prepareWorktreeRemoval(entry.row.worktree.path)"
                >
                  {{ WORKTREE_COPY.remove }}
                </GcButton>
                <div v-if="entry.row.error && !isSchedulerSaturated(entry.row.error)" role="alert" class="text-red">
                  <p>{{ WORKTREE_COPY.unavailable }}</p>
                  <p>{{ entry.row.error.message }}</p>
                </div>
              </div>
              <GcWorktreeStatus v-if="entry.row.state !== null && entry.row.worktree.unavailableReason == null" :status="entry.row.state.status" />
              </div>
            </GcContextMenu>
          </ul>
        </template>
      </template>
    </section>
  </GcCard>
</template>
