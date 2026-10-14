<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcDashboardCard from '@/components/molecules/GcDashboardCard.vue'
import { storeToRefs } from 'pinia'
import { computed, reactive, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import type { DashboardAction } from '@/composables/useDashboardAttention'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { DASHBOARD_ATTENTION_COPY, DASHBOARD_CARD_ROW_LIMIT, WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_POLISH_COPY } from '@/constants/dashboardPolish'
import { useRepositoryStore } from '@/stores/repository'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useShellStore } from '@/stores/shell'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'

const repository = useRepositoryStore()
const dashboard = useDashboardRepositoriesStore()
const shell = useShellStore()
const messages = useMessagesStore()
const { repoPath, loadState } = storeToRefs(repository)
const { groups, valid, empty, checking, incomplete } = useDashboardAttention()
const { openPath } = useRepositoryNavigation()
const pendingPath = ref<string | null>(null)
const pendingAction = ref<DashboardAction | null>(null)
const actionError = ref<string | null>(null)
const expandedGroups = reactive(new Set<string>())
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
  <GcDashboardCard class="attention-card" :class="{ 'attention-card-clear': caughtUp }">
    <div class="attention-heading shrink-0 px-gc-16 py-gc-12">
      <GcSectionHeader variant="panel" :title="WORKSPACE_COPY.attention" />
    </div>
    <div class="attention-content">
      <div v-if="groups.length > 0" class="attention-groups">
        <section v-for="group in groups" :key="group.id" class="attention-group px-gc-14 py-gc-10" :class="{ 'attention-group-conflicts': group.id === 'conflicts' }">
          <GcSectionHeader variant="eyebrow" as="h3" :title="group.title" class="mb-gc-8" />
          <ul class="space-y-gc-10">
            <li v-for="item in expandedGroups.has(group.id) ? group.items : group.items.slice(0, DASHBOARD_CARD_ROW_LIMIT)" :key="item.id" class="attention-item flex items-center gap-gc-10">
              <GcIcon :name="item.icon" class="mt-gc-2 shrink-0" :class="item.actionId === 'conflicts' ? 'text-red' : 'text-tx2'" />
              <div class="min-w-0 flex-1">
                <p class="break-words text-gc-13 font-semibold" :title="visibleRepositoryText(item.repoPath)">{{ item.repositoryName }}</p>
                <p class="mt-gc-2 text-gc-12" :class="item.actionId === 'conflicts' ? 'text-red' : 'text-tx2'">{{ item.title }}</p>
                <p v-if="item.stale" class="text-gc-11 text-tx3">{{ WORKSPACE_COPY.stale }}</p>
              </div>
              <GcButton variant="ghost" size="wrapped" class="attention-action" :disabled="pendingPath !== null || item.checking" :aria-label="DASHBOARD_ATTENTION_COPY.actionLabel(item.action, item.repositoryName)" @click="act(item.repoPath, item.actionId, item.stale)">
                {{ pendingPath === item.repoPath && pendingAction === item.actionId ? DASHBOARD_ATTENTION_COPY.pending : item.action }}
              </GcButton>
            </li>
          </ul>
          <GcButton v-if="group.items.length > DASHBOARD_CARD_ROW_LIMIT && !expandedGroups.has(group.id)" size="text" variant="accentSoft" type="button" class="mt-gc-10" @click="expandedGroups.add(group.id)">
            {{ DASHBOARD_ATTENTION_COPY.showAll(group.items.length) }}
          </GcButton>
        </section>
      </div>
      <GcEmptyState v-else-if="empty" icon="check" :line="DASHBOARD_ATTENTION_COPY.empty" />
      <p v-else-if="caughtUp" class="flex items-start gap-gc-8 p-gc-14 text-gc-12 text-tx2"><GcIcon name="check" class="shrink-0 text-green" />{{ DASHBOARD_POLISH_COPY.caughtUp }}</p>
      <p v-else-if="!checking" class="p-gc-14 text-gc-12 text-tx2">{{ DASHBOARD_ATTENTION_COPY.unavailable }}</p>
      <div v-if="!checking && incomplete > 0" class="px-gc-14 pb-gc-14 text-gc-12 text-tx2">
        <span>{{ DASHBOARD_ATTENTION_COPY.incomplete(incomplete) }}</span>{{ ' ' }}
        <GcButton size="text" variant="accentSoft" type="button" class="ml-gc-4 mt-gc-6" @click="dashboard.showStatusIssues()">{{ DASHBOARD_ATTENTION_COPY.showIncomplete }}</GcButton>
      </div>
    </div>
  </GcDashboardCard>
</template>

<style scoped>
.attention-card { --gc-island-border: var(--gc-bd2); --attention-motion: 140ms; }
.attention-heading { border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.attention-group + .attention-group { border-top: var(--gc-size-1) solid var(--gc-bd2); }
.attention-card-clear .attention-heading { border-bottom: 0; padding-bottom: 0; }
.attention-group-conflicts { border-left: var(--gc-size-2) solid color-mix(in srgb, var(--gc-red) 55%, transparent); }
.attention-action { max-width: 40%; transition: background-color var(--attention-motion), color var(--attention-motion); }
.attention-action:hover, .attention-action:focus-visible { background: var(--gc-elev); color: var(--gc-tx); }
@media (prefers-reduced-motion: reduce) {
  .attention-action { transition: none; }
}
</style>
