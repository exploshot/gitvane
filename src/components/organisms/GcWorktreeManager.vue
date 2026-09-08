<script setup lang="ts">
import { computed, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcDestructiveConfirmation from '@/components/molecules/GcDestructiveConfirmation.vue'
import GcWorktreeStatus from '@/components/molecules/GcWorktreeStatus.vue'
import { CONTEXT_MENU_COPY, conditionalItem } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRepositoryStore } from '@/stores/repository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useWorktreeActions } from '@/composables/useWorktreeActions'
import type { TabId } from '@/stores/workspace'
import type { WorktreeRow } from '@/composables/useWorktrees'


const store = useRepositoryStore()
const props = withDefaults(defineProps<{ initialBranch?: string }>(), { initialBranch: '' })
const navigation = useRepositoryNavigation()
const {
  repoPath, loadGeneration, worktreeDraft, worktreeRows, worktreeLoadState, worktreeError,
  worktreeMutationPending, worktreeConfirmation,
} = storeToRefs(store)
const actions = useWorktreeActions()
const {
  pending: actionPending, actionError, notice: actionNotice, partialRemoval,
} = actions
const {
  state: confirmationState, cancel: cancelConfirmation, confirm: confirmRemoval, selectMainline,
} = actions.confirmation
const busy = computed(() => worktreeLoadState.value === 'loading' || worktreeMutationPending.value
  || actionPending.value || confirmationState.value !== null)
const canPrune = computed(() => worktreeRows.value.some((row) => row.worktree.prunable))
const { unavailable: menuUnavailable, labels: menuLabels } = CONTEXT_MENU_COPY

function worktreeActions(row: WorktreeRow): ContextMenuAction[] {
  const removable = !row.worktree.locked && row.state?.isCurrent !== true
  const branchName = row.worktree.branchName
  return [
    conditionalItem(!busy.value, 'open', WORKTREE_COPY.open, menuUnavailable.worktreeBusy),
    conditionalItem(!busy.value && removable, 'remove', WORKTREE_COPY.remove,
      busy.value ? menuUnavailable.worktreeBusy : menuUnavailable.worktreeRemoval, true),
    conditionalItem(!busy.value, row.worktree.locked ? 'unlock' : 'lock',
      row.worktree.locked ? WORKTREE_COPY.unlock : menuLabels.lockWorktree, menuUnavailable.worktreeBusy),
    conditionalItem(!busy.value && removable && branchName !== null, 'remove-with-branch', menuLabels.removeWorktreeAndBranch,
      busy.value ? menuUnavailable.worktreeBusy : WORKTREE_COPY.noBranch, true),
  ]
}
const loadedGeneration = new Map<TabId, number>()
watch(() => props.initialBranch, branch => { if (branch.trim()) store.setWorktreeDraftBranch(branch) }, { immediate: true })

// NGG-150: a tab switch alone must not re-trigger a load.
watch(
  () => [store.activeTabId, repoPath.value, loadGeneration.value] as const,
  ([tabId, , generation]) => {
    const key = tabId ?? UNATTACHED_TAB_KEY
    if (loadedGeneration.get(key) === generation) return
    loadedGeneration.set(key, generation)
    void store.loadWorktrees()
  },
  { immediate: true },
)

async function createWorktree(): Promise<void> {
  const scope = store.activeTabId
  const { name, path, branch } = worktreeDraft.value
  if (await store.addWorktree(name, path, branch, scope)) store.resetWorktreeDraft(scope)
}

async function chooseWorktreeAction(action: string, row: WorktreeRow): Promise<void> {
  const path = row.worktree.path
  const branchName = row.worktree.branchName
  if (action === 'open') await navigation.openPath(path)
  else if (action === 'remove') store.requestWorktreeRemoval(path)
  else if (action === 'lock') await actions.setLock(path, true)
  else if (action === 'unlock') await actions.setLock(path, false)
  else if (action === 'remove-with-branch' && branchName !== null) actions.requestRemovalWithBranch(path, branchName)
}
</script>

<template>
  <GcCard>
    <section :aria-label="WORKTREE_COPY.heading" :aria-busy="busy" class="flex flex-col gap-gc-12 p-gc-14 font-sans text-gc-13 text-tx">
      <div class="flex flex-wrap items-center justify-between gap-gc-8">
        <GcSectionLabel :label="WORKTREE_COPY.heading" />
        <GcButton :disabled="repoPath === null || busy" @click="store.loadWorktrees()">
          {{ WORKTREE_COPY.refresh }}
        </GcButton>
      </div>
      <p v-if="repoPath === null" class="text-tx3">{{ WORKTREE_COPY.idle }}</p>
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
        <div v-if="worktreeError" role="alert" class="text-red">
          <p>{{ worktreeError.message }}</p>
          <p class="font-mono">{{ worktreeError.code }}</p>
        </div>
        <div v-if="actionError" role="alert" data-ui="worktree-action.error" class="text-red">
          <p>{{ actionError.message }}</p>
          <p class="font-mono">{{ actionError.code }}</p>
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
        <GcModal
          v-if="worktreeConfirmation"
          open
          role="alertdialog"
          :title="worktreeConfirmation.kind === 'remove' ? WORKTREE_COPY.confirmRemove : WORKTREE_COPY.confirmPrune"
          @close="store.cancelWorktreeConfirmation()"
        >
          <div class="flex flex-col gap-gc-8">
            <template v-if="worktreeConfirmation.kind === 'prune'">
              <p class="break-all font-mono">{{ worktreeConfirmation.repoPath }}</p>
              <p>{{ WORKTREE_COPY.pruneScope }}</p>
            </template>
            <ul>
              <li v-for="target in worktreeConfirmation.paths" :key="target" class="break-all font-mono">{{ target }}</li>
            </ul>
            <div class="flex gap-gc-8">
              <GcButton @click="store.cancelWorktreeConfirmation()">{{ WORKTREE_COPY.cancel }}</GcButton>
              <GcButton :disabled="busy" @click="store.confirmWorktreeMutation()">{{ WORKTREE_COPY.confirm }}</GcButton>
            </div>
          </div>
        </GcModal>
        <p v-if="worktreeLoadState === 'loading'" role="status" class="text-tx3">{{ WORKTREE_COPY.loading }}</p>
        <template v-if="worktreeLoadState === 'ready'">
          <GcButton :disabled="busy || !canPrune" @click="store.requestWorktreePrune()">{{ WORKTREE_COPY.prune }}</GcButton>
          <p v-if="worktreeRows.length === 0" class="text-tx3">{{ WORKTREE_COPY.empty }}</p>
          <ul v-else class="flex flex-col gap-gc-12">
            <GcContextMenu v-for="row in worktreeRows" :key="row.worktree.path" as="li"
              :actions="worktreeActions(row)" @select="chooseWorktreeAction($event, row)">
              <div
                :data-worktree-path="row.worktree.path"
                :data-current="row.state?.isCurrent === true"
                class="overflow-hidden rounded-gc-8 border"
                :class="row.state?.isCurrent ? 'border-ac bg-acbg' : 'border-bd bg-panel'"
              >
              <div class="flex flex-col gap-gc-8 p-gc-12">
                <p class="break-all font-mono">{{ row.worktree.path }}</p>
                <p class="break-all text-tx2">{{ row.worktree.branchName === null ? WORKTREE_COPY.detached : row.worktree.branchName }}</p>
                <p class="break-all font-mono text-gc-11 text-tx3">{{ row.worktree.headOid === null ? WORKTREE_COPY.unborn : row.worktree.headOid }}</p>
                <div class="flex flex-wrap gap-gc-6">
                  <GcStatusPill v-if="row.state?.isCurrent" tone="passed" :label="WORKTREE_COPY.current" data-worktree-state="current" />
                  <GcStatusPill v-if="row.worktree.locked" tone="neutral" :label="WORKTREE_COPY.locked" data-worktree-state="locked" />
                  <GcStatusPill v-if="row.worktree.prunable" tone="neutral" :label="WORKTREE_COPY.prunable" data-worktree-state="prunable" />
                </div>
                <GcButton
                  v-if="row.state !== null && !row.state.isCurrent"
                  data-worktree-remove
                  :disabled="busy || row.worktree.locked || row.state.worktree.locked"
                  @click="store.requestWorktreeRemoval(row.worktree.path)"
                >
                  {{ WORKTREE_COPY.remove }}
                </GcButton>
                <div v-if="row.error" role="alert" class="text-red">
                  <p>{{ WORKTREE_COPY.unavailable }}</p>
                  <p>{{ row.error.message }}</p>
                  <p class="font-mono">{{ row.error.code }}</p>
                </div>
              </div>
              <GcWorktreeStatus v-if="row.state !== null" :status="row.state.status" />
              </div>
            </GcContextMenu>
          </ul>
        </template>
      </template>
    </section>
  </GcCard>
</template>
