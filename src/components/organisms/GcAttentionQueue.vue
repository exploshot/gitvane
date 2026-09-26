<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import type { DashboardAction } from '@/composables/useDashboardAttention'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

const repository = useRepositoryStore()
const shell = useShellStore()
const { repoPath, displayRepositoryPath, loadState, error, stagingError, repositoryName } = storeToRefs(repository)
const { items, valid } = useDashboardAttention()
const { openPath } = useRepositoryNavigation()

function act(action: DashboardAction): void {
  if (loadState.value !== 'ready') return
  shell.navigate({ view: 'repository', surface: action === 'conflicts' ? 'conflicts' : 'graph' })
  if (action === 'changes') repository.selectUncommitted()
}
</script>

<template>
  <GcCard>
    <div class="border-b border-bd px-gc-14 py-gc-12">
      <GcSectionLabel :label="WORKSPACE_COPY.attention" />
      <p class="mt-gc-4 text-gc-10_5 text-tx3">{{ WORKSPACE_COPY.scope }}</p>
      <p v-if="repoPath" :title="displayRepositoryPath ?? undefined" class="mt-gc-6 truncate text-gc-12 text-tx2">{{ repositoryName }}</p>
    </div>
    <div v-if="loadState === 'error'" role="alert" class="p-gc-14">
      <p class="text-gc-12 text-red">{{ error?.message ?? WORKSPACE_COPY.unavailable }}</p>
      <GcButton v-if="repoPath" class="mt-gc-12" @click="openPath(repoPath)">{{ WORKSPACE_COPY.retry }}</GcButton>
    </div>
    <p v-else-if="loadState === 'loading'" role="status" class="p-gc-14 text-gc-12 text-tx2">{{ WORKSPACE_COPY.loading }}</p>
    <p v-else-if="loadState === 'idle'" class="p-gc-14 text-gc-12 text-tx2">{{ WORKSPACE_COPY.idle }}</p>
    <p v-else-if="stagingError" role="alert" class="p-gc-14 text-gc-12 text-amber">{{ stagingError.message }}</p>
    <p v-else-if="!valid" role="status" class="p-gc-14 text-gc-12 text-amber">{{ WORKSPACE_COPY.unavailable }}</p>
    <ul v-else-if="items.length > 0" class="divide-y divide-bd">
      <li v-for="item in items" :key="item.id">
        <button type="button" class="flex w-full items-start gap-gc-10 px-gc-14 py-gc-12 text-left hover:bg-elev focus-visible:outline focus-visible:outline-ac" @click="act(item.id)">
          <GcIcon :name="item.icon" class="mt-gc-2 shrink-0 text-amber" />
          <span class="min-w-0 flex-1"><span class="block text-gc-12 font-medium">{{ item.title }}</span><span class="mt-gc-4 block text-gc-11 text-ac2">{{ item.action }}</span></span>
          <GcIcon name="chevron" class="shrink-0 -rotate-90 text-tx3" />
        </button>
      </li>
    </ul>
    <p v-else class="flex items-start gap-gc-8 p-gc-14 text-gc-12 text-tx2"><GcIcon name="check" class="shrink-0 text-green" />{{ WORKSPACE_COPY.clear }}</p>
  </GcCard>
</template>
