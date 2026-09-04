<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { watch } from 'vue'

import NavigationRail from '@/components/organisms/NavigationRail.vue'
import StatusBar from '@/components/organisms/StatusBar.vue'
import TopBar from '@/components/organisms/TopBar.vue'
import AppShell from '@/components/templates/AppShell.vue'
import AgentsView from '@/components/views/AgentsView.vue'
import DashboardView from '@/components/views/DashboardView.vue'
import PullRequestsView from '@/components/views/PullRequestsView.vue'
import RepositoryView from '@/components/views/RepositoryView.vue'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

const shell = useShellStore()
const { activeView } = storeToRefs(shell)
const { loadState } = storeToRefs(useRepositoryStore())
const views = { home: DashboardView, repository: RepositoryView, pullRequests: PullRequestsView, agents: AgentsView }

watch(loadState, (state) => {
  if (state === 'ready') shell.setActiveView('repository')
})
</script>

<template>
  <AppShell>
    <template #rail><NavigationRail /></template>
    <template #topbar><TopBar /></template>
    <component :is="views[activeView]" />
    <template #statusbar><StatusBar /></template>
  </AppShell>
</template>
