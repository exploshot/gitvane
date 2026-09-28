<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import type { DashboardAction } from '@/composables/useDashboardAttention'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { DASHBOARD_ATTENTION_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import { useRepositoryStore } from '@/stores/repository'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useShellStore } from '@/stores/shell'
import { errorMessage } from '@/utils/ipcError'

const repository = useRepositoryStore()
const dashboard = useDashboardRepositoriesStore()
const shell = useShellStore()
const { repoPath, loadState } = storeToRefs(repository)
const { groups, valid, hasStatus, empty, checking, incomplete } = useDashboardAttention()
const { openPath } = useRepositoryNavigation()
const pendingPath = ref<string | null>(null)
const pendingAction = ref<DashboardAction | null>(null)
const actionError = ref<string | null>(null)

async function act(path: string, action: DashboardAction): Promise<void> {
  if (pendingPath.value !== null) return
  pendingPath.value = path
  pendingAction.value = action
  actionError.value = null
  try {
    await openPath(path)
    if (repoPath.value !== path || loadState.value !== 'ready') {
      actionError.value = DASHBOARD_ATTENTION_COPY.openFailed
      return
    }
    shell.navigate({ view: 'repository', surface: action === 'conflicts' ? 'conflicts' : 'graph' })
    if (action === 'changes') repository.selectUncommitted()
  } catch (reason: unknown) {
    actionError.value = errorMessage(reason, DASHBOARD_ATTENTION_COPY.openFailed)
  } finally {
    pendingPath.value = null
    pendingAction.value = null
  }
}
</script>

<template>
  <GcCard class="attention-card">
    <div class="shrink-0 border-b border-bd px-gc-16 py-gc-14">
      <h2 class="text-gc-13 font-semibold text-tx">{{ WORKSPACE_COPY.attention }}</h2>
    </div>
    <div class="attention-scroll focus-visible:outline focus-visible:-outline-offset-2 focus-visible:outline-ac" role="region" :aria-label="WORKSPACE_COPY.attention" tabindex="0">
      <p v-if="actionError" role="alert" class="p-gc-14 text-gc-12 text-red">{{ actionError }}</p>
      <div v-if="groups.length > 0" class="divide-y divide-bd">
        <section v-for="group in groups" :key="group.id" class="px-gc-14 py-gc-12">
          <h3 class="mb-gc-12 text-gc-11 font-semibold text-tx2">{{ group.title }}</h3>
          <ul class="space-y-gc-16">
            <li v-for="item in group.items" :key="item.id" class="flex items-start gap-gc-10">
              <GcIcon :name="item.icon" class="mt-gc-2 shrink-0" :class="item.actionId === 'conflicts' ? 'text-red' : 'text-amber'" />
              <div class="min-w-0 flex-1">
                <p class="truncate text-gc-13 font-semibold" :title="item.repoPath">{{ item.repositoryName }}</p>
                <p class="mt-gc-4 text-gc-12" :class="item.actionId === 'conflicts' ? 'text-red' : 'text-tx2'">{{ item.title }}</p>
                <p v-if="item.lastKnown" class="mt-gc-4 text-gc-11 text-tx2">{{ WORKSPACE_COPY.snapshot }}</p>
                <GcButton class="mt-gc-8 !h-auto !min-h-gc-28 !whitespace-normal !py-gc-4 !text-gc-12" :disabled="pendingPath !== null" :aria-label="DASHBOARD_ATTENTION_COPY.actionLabel(item.action, item.repositoryName)" @click="act(item.repoPath, item.actionId)">
                  {{ pendingPath === item.repoPath && pendingAction === item.actionId ? DASHBOARD_ATTENTION_COPY.pending : item.action }}
                </GcButton>
              </div>
            </li>
          </ul>
        </section>
      </div>
      <p v-else-if="empty" class="p-gc-14 text-gc-12 text-tx2">{{ DASHBOARD_ATTENTION_COPY.empty }}</p>
      <p v-else-if="!checking && valid" class="flex items-start gap-gc-8 p-gc-14 text-gc-12 text-tx2"><GcIcon name="check" class="shrink-0 text-green" />{{ DASHBOARD_ATTENTION_COPY.clear }}</p>
      <p v-else-if="!checking && hasStatus" class="p-gc-14 text-gc-12 text-tx2">{{ DASHBOARD_ATTENTION_COPY.partialClear }}</p>
      <p v-else-if="!checking" class="p-gc-14 text-gc-12 text-tx2">{{ DASHBOARD_ATTENTION_COPY.unavailable }}</p>
      <p v-if="checking" role="status" class="p-gc-14 text-gc-12 text-tx2">{{ DASHBOARD_ATTENTION_COPY.checking }}</p>
      <div v-else-if="incomplete > 0" class="px-gc-14 pb-gc-14 text-gc-12 text-tx2">
        <p>{{ DASHBOARD_ATTENTION_COPY.incomplete(incomplete) }}</p>
        <button type="button" class="mt-gc-6 text-ac2 focus-visible:outline focus-visible:outline-ac" @click="dashboard.showStatusIssues()">{{ DASHBOARD_ATTENTION_COPY.showIncomplete(incomplete) }}</button>
      </div>
    </div>
  </GcCard>
</template>

<style scoped>
.attention-card { display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; overflow: hidden; }
.attention-scroll { min-height: 0; overflow: auto; overscroll-behavior: contain; }
</style>
