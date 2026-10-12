<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import GcWorktreeConfirmation from '@/components/molecules/GcWorktreeConfirmation.vue'
import GcWorktreeStatus from '@/components/organisms/GcWorktreeStatus.vue'
import GcRemoteWorkerPanel from '@/components/organisms/GcRemoteWorkerPanel.vue'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { AGENT_LEASE_COPY, formatLeaseRemaining, isStoppableAgentLease, leaseStatusTone } from '@/constants/agentWorktreeLease'
import { CONTEXT_MENU_COPY, conditionalItem } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { WORKTREE_COPY, WORKTREE_UNAVAILABLE_REASON_COPY } from '@/constants/worktrees'
import { worktreeDefaults } from '@/utils/worktreeSettings'
import { useSettingsStore } from '@/stores/settings'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { useClock } from '@/composables/useClock'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useWorktreeActions } from '@/composables/useWorktreeActions'
import { retainOpenWorktreeTabs } from '@/utils/worktreeLoadCache'
import type { TabId } from '@/stores/workspace'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { AgentWorktreeLease, IpcError } from '@/types/generated/bindings'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { isSchedulerSaturated } from '@/utils/ipcError'


const store = useRepositoryStore()
const settings = useSettingsStore()
const messages = useMessagesStore()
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
watch(worktreeError, failure => {
  if (failure !== null && !isSchedulerSaturated(failure)) messages.add({
    key: `${repoPath.value}:worktree:${failure.code}:${failure.message}`,
    severity: 'error', source: WORKTREE_COPY.heading, text: failure.message,
  })
})
watch(worktreeRows, rows => {
  for (const row of rows) {
    const reason = row.worktree.unavailableReason === undefined || row.worktree.unavailableReason === null
      ? row.error?.code === 'worktree_not_a_working_tree' ? WORKTREE_UNAVAILABLE_REASON_COPY.missing : null
      : WORKTREE_UNAVAILABLE_REASON_COPY[row.worktree.unavailableReason]
    if (reason === null || reason === undefined) continue
    const subject = `${repoPath.value}:${row.worktree.path}`
    if (messages.items.some(item => item.identity.kind === 'worktree-inspection'
      && item.identity.subject === subject && item.text === reason)) continue
    messages.add({ key: `worktree-inspection:${subject}`, identity: { kind: 'worktree-inspection', subject },
      severity: 'warning', source: WORKTREE_COPY.heading, text: reason, detail: row.worktree.path })
  }
}, { immediate: true })
const actions = useWorktreeActions()
const {
  pending: actionPending, actionError, notice: actionNotice, partialRemoval,
} = actions
watch(() => actionError.value?.message, failure => {
  if (failure) messages.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: WORKTREE_COPY.heading, text: failure,
    detail: actionError.value?.code })
}, { immediate: true })
watch(actionNotice, message => {
  if (message) messages.add({ key: `${repoPath.value}:${message}`, severity: 'info', source: WORKTREE_COPY.heading, text: message })
})
watch(() => partialRemoval.value?.message, failure => {
  const partial = partialRemoval.value
  if (failure && partial) messages.add({ key: `${repoPath.value}:${failure}`, severity: 'warning', source: WORKTREE_COPY.heading,
    text: WORKTREE_COPY.branchSurvives(partial.worktreePath, partial.branchName), detail: failure,
    action: { label: WORKTREE_COPY.dismiss, run: async () => actions.dismissOutcome() } })
}, { immediate: true })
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
watch(() => worktreeOpenError.value?.message, failure => {
  if (failure) messages.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: WORKTREE_COPY.heading, text: failure })
})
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

watch(() => worktreeDraft.value.name, (name, previous) => {
  const defaults = worktreeDefaults(name, repoPath.value ?? '', settings.settings.worktrees)
  const oldDefaults = worktreeDefaults(previous ?? '', repoPath.value ?? '', settings.settings.worktrees)
  if (worktreeDraft.value.branch === '' || worktreeDraft.value.branch === oldDefaults.branch) worktreeDraft.value.branch = defaults.branch
  if (worktreeDraft.value.path === '' || worktreeDraft.value.path === oldDefaults.path) worktreeDraft.value.path = defaults.path
})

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
  <GcIsland>
    <section :aria-label="WORKTREE_COPY.heading" :aria-busy="busy" data-ui="worktree-manager" class="flex flex-col gap-gc-12 p-gc-14 font-sans text-gc-13 text-tx">
      <div class="flex flex-wrap items-center justify-between gap-gc-8">
        <GcSectionHeader variant="eyebrow" :title="WORKTREE_COPY.heading" />
        <GcButton :disabled="!repositoryReady || busy" @click="refreshWorktrees()">
          {{ WORKTREE_COPY.refresh }}
        </GcButton>
      </div>
      <GcEmptyState v-if="repoPath === null" icon="folder" :line="WORKTREE_COPY.idle" />
      <div v-else-if="loadState === 'error'" />
      <p v-else-if="!repositoryReady" role="status" class="text-tx3">{{ WORKTREE_COPY.repositoryLoading }}</p>
      <template v-else>
        <form class="flex flex-col gap-gc-8" @submit.prevent="createWorktree">
          <GcFormField class="flex flex-col gap-gc-4" :label="WORKTREE_COPY.name">
            
            <GcTextInput variant="settings" v-model="worktreeDraft.name" :label="WORKTREE_COPY.name" name="worktreeName" :disabled="busy" />
          </GcFormField>
          <GcFormField class="flex flex-col gap-gc-4" :label="WORKTREE_COPY.path">
            
            <GcTextInput variant="settings" v-model="worktreeDraft.path" mono :label="WORKTREE_COPY.path" name="worktreePath" :disabled="busy" />
          </GcFormField>
          <GcFormField class="flex flex-col gap-gc-4" :label="WORKTREE_COPY.branch">
            
            <GcTextInput variant="settings" v-model="worktreeDraft.branch" :label="WORKTREE_COPY.branch" name="worktreeBranch" :disabled="busy" />
          </GcFormField>
          <GcButton type="submit" variant="primary" :disabled="busy || worktreeConfirmation !== null">
            {{ WORKTREE_COPY.add }}
          </GcButton>
        </form>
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
          <GcEmptyState v-if="worktreeRows.length === 0" icon="folder" :line="WORKTREE_COPY.empty" />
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
                <p v-if="entry.row.worktree.unavailableReason == null" class="break-all font-mono text-gc-11 text-tx3"><template v-if="entry.row.worktree.headOid === null">{{ WORKTREE_COPY.unborn }}</template><GcOidToken v-else :oid="entry.row.worktree.headOid" mode="full" /></p>
                <div class="flex flex-wrap gap-gc-6">
                  <GcStatusPill v-if="entry.row.state?.isCurrent" tone="success" :label="WORKTREE_COPY.current" data-worktree-state="current" />
                  <GcStatusPill v-if="entry.row.worktree.locked" tone="neutral" :label="WORKTREE_COPY.locked" data-worktree-state="locked" />
                  <GcStatusPill v-if="entry.row.worktree.prunable" tone="neutral" :label="WORKTREE_COPY.prunable" data-worktree-state="prunable" />
                  <GcStatusPill v-if="entry.row.worktree.unavailableReason != null" tone="danger" label="" data-worktree-state="unavailable" />
                </div>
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
                <GcButton v-if="entry.blockedReason !== null && canPrepareRemoval(entry.row)"
                  data-worktree-remove disabled>{{ WORKTREE_COPY.remove }}</GcButton>
                <GcButton
                  v-else-if="canPrepareRemoval(entry.row)"
                  data-worktree-remove
                  :disabled="busy || entry.row.worktree.locked || entry.row.state?.worktree.locked === true"
                  @click="store.prepareWorktreeRemoval(entry.row.worktree.path)"
                >
                  {{ WORKTREE_COPY.remove }}
                </GcButton>

              </div>
              <GcWorktreeStatus v-if="entry.row.state !== null && entry.row.worktree.unavailableReason == null" :status="entry.row.state.status" />
              </div>
            </GcContextMenu>
          </ul>
        </template>
      </template>
    </section>
  </GcIsland>
</template>
