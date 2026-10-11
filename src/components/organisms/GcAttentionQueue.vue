<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import type { DashboardAction } from '@/composables/useDashboardAttention'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { DASHBOARD_ATTENTION_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_POLISH_COPY } from '@/constants/dashboardPolish'
import { useRepositoryStore } from '@/stores/repository'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useShellStore } from '@/stores/shell'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage } from '@/utils/ipcError'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'

const repository = useRepositoryStore()
const dashboard = useDashboardRepositoriesStore()
const shell = useShellStore()
const messages = useMessagesStore()
const { repoPath, loadState } = storeToRefs(repository)
const { groups, valid, empty, checking, incomplete } = useDashboardAttention()
const backgroundTasks = useBackgroundTasksStore()
watch(() => [checking.value, valid.value, incomplete.value] as const, ([pending, ready, missing]) => {
  if (pending) return
  if (!ready) backgroundTasks.warn({ kind: 'component-progress', subject: WORKSPACE_COPY.attention,
    identityKey: DASHBOARD_ATTENTION_COPY.unavailable }, DASHBOARD_ATTENTION_COPY.unavailable)
  if (missing > 0) backgroundTasks.warn({ kind: 'component-progress', subject: WORKSPACE_COPY.attention,
    identityKey: DASHBOARD_ATTENTION_COPY.partialClear }, DASHBOARD_ATTENTION_COPY.incomplete(missing))
}, { immediate: true })
watch(() => groups.value.flatMap(group => group.items.filter(item => item.stale)), staleItems => {
  for (const item of staleItems) backgroundTasks.warn({ kind: 'component-progress', repoPath: item.repoPath,
    subject: WORKSPACE_COPY.attention, identityKey: item.id }, WORKSPACE_COPY.stale)
}, { immediate: true })
const { openPath } = useRepositoryNavigation()
const pendingPath = ref<string | null>(null)
const pendingAction = ref<DashboardAction | null>(null)
const actionError = ref<string | null>(null)
const caughtUp = computed(() => !checking.value && valid.value && incomplete.value === 0 && groups.value.length === 0 && actionError.value === null)

async function act(path: string, action: DashboardAction, stale: boolean): Promise<void> {
  if (pendingPath.value !== null) return
  pendingPath.value = path
  pendingAction.value = action
  actionError.value = null
  try {
    const opening = openPath(path, null, { deferNavigation: true })
    const navigationRevision = shell.navigationRevision
    await opening
    if (shell.navigationRevision !== navigationRevision) return
    if (repoPath.value !== path || loadState.value !== 'ready') {
      const message = errorMessage(repository.error ?? repository.graphLoadError ?? repository.stagingError,
        DASHBOARD_ATTENTION_COPY.openFailed)
      actionError.value = message
      messages.add({ key: `${path}:${message}`, severity: 'error', source: WORKSPACE_COPY.attention, text: message })
      return
    }
    const refreshed = await repository.refreshRepository()
    if (!refreshed || repoPath.value !== path || loadState.value !== 'ready' || repository.status === null
      || repository.error !== null || repository.stagingError !== null || repository.graphLoadError !== null
      || repository.branchLoadError !== null || !repository.branchesLoaded) {
      const message = errorMessage(repository.refreshError ?? repository.branchLoadError ?? repository.graphLoadError
        ?? repository.stagingError ?? repository.error, DASHBOARD_ATTENTION_COPY.refreshFailed)
      actionError.value = message
      messages.add({ key: `${path}:${message}`, severity: 'error', source: WORKSPACE_COPY.attention, text: message })
      return
    }
    if (shell.navigationRevision !== navigationRevision) return
    if (stale) {
      shell.navigate({ view: 'repository', surface: 'graph' })
      return
    }
    shell.navigate({ view: 'repository', surface: action === 'conflicts' ? 'conflicts' : 'graph' })
    if (action === 'changes') repository.selectUncommitted()
  } catch (reason: unknown) {
    const message = errorMessage(reason, DASHBOARD_ATTENTION_COPY.openFailed)
    actionError.value = message
    messages.add({ key: `${path}:${message}`, severity: 'error', source: WORKSPACE_COPY.attention, text: message })
  } finally {
    pendingPath.value = null
    pendingAction.value = null
  }
}
</script>

<template>
  <GcCard class="attention-card" :class="{ 'attention-card-clear': caughtUp }">
    <div class="attention-heading shrink-0 px-gc-16 py-gc-12">
      <h2 class="text-gc-14 font-semibold text-tx">{{ WORKSPACE_COPY.attention }}</h2>
    </div>
    <div class="attention-scroll focus-visible:outline focus-visible:-outline-offset-2 focus-visible:outline-ac" role="region" :aria-label="WORKSPACE_COPY.attention" tabindex="0">
      <div v-if="groups.length > 0" class="attention-groups">
        <section v-for="group in groups" :key="group.id" class="attention-group px-gc-14 py-gc-10" :class="{ 'attention-group-conflicts': group.id === 'conflicts' }">
          <h3 class="mb-gc-8 text-gc-11 font-semibold text-tx2">{{ group.title }}</h3>
          <ul class="space-y-gc-10">
            <li v-for="item in group.items" :key="item.id" class="attention-item flex items-center gap-gc-10">
              <GcIcon :name="item.icon" class="mt-gc-2 shrink-0" :class="item.actionId === 'conflicts' ? 'text-red' : 'text-tx2'" />
              <div class="min-w-0 flex-1">
                <p class="truncate text-gc-13 font-semibold" :title="visibleRepositoryText(item.repoPath)">{{ item.repositoryName }}</p>
                <p class="mt-gc-2 text-gc-12" :class="item.actionId === 'conflicts' ? 'text-red' : 'text-tx2'">{{ item.title }}</p>
              </div>
              <GcButton variant="ghost" size="row" class="attention-action !h-auto !min-h-gc-28 !whitespace-normal !py-gc-4 !text-gc-12" :disabled="pendingPath !== null || item.checking" :aria-label="DASHBOARD_ATTENTION_COPY.actionLabel(item.action, item.repositoryName)" @click="act(item.repoPath, item.actionId, item.stale)">
                {{ pendingPath === item.repoPath && pendingAction === item.actionId ? DASHBOARD_ATTENTION_COPY.pending : item.action }}
              </GcButton>
            </li>
          </ul>
        </section>
      </div>
      <p v-else-if="empty" class="p-gc-14 text-gc-12 text-tx2">{{ DASHBOARD_ATTENTION_COPY.empty }}</p>
      <p v-else-if="caughtUp" class="flex items-start gap-gc-8 p-gc-14 text-gc-12 text-tx2"><GcIcon name="check" class="shrink-0 text-green" />{{ DASHBOARD_POLISH_COPY.caughtUp }}</p>
      <div v-else-if="!checking" />
      <div v-if="!checking && incomplete > 0" class="px-gc-14 pb-gc-14 text-gc-12 text-tx2">
        <button type="button" class="mt-gc-6 text-ac2 focus-visible:outline focus-visible:outline-ac" @click="dashboard.showStatusIssues()">{{ DASHBOARD_ATTENTION_COPY.showIncomplete }}</button>
      </div>
    </div>
  </GcCard>
</template>

<style scoped>
.attention-card { --gc-island-border: var(--gc-bd2); --attention-motion: 140ms; display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; overflow: hidden; }
.attention-heading { border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.attention-group + .attention-group { border-top: var(--gc-size-1) solid var(--gc-bd2); }
.attention-card-clear .attention-heading { border-bottom: 0; padding-bottom: 0; }
.attention-group-conflicts { border-left: var(--gc-size-2) solid color-mix(in srgb, var(--gc-red) 55%, transparent); }
.attention-action { max-width: 40%; transition: background-color var(--attention-motion), color var(--attention-motion); }
.attention-action:hover, .attention-action:focus-visible { background: var(--gc-elev); color: var(--gc-tx); }
.attention-scroll { min-height: 0; overflow: auto; overscroll-behavior: contain; scrollbar-gutter: stable; }
@media (prefers-reduced-motion: reduce) {
  .attention-action { transition: none; }
}
</style>
