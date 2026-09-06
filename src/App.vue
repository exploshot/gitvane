<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import { storeToRefs } from 'pinia'

import NavigationRail from '@/components/organisms/NavigationRail.vue'
import StatusBar from '@/components/organisms/StatusBar.vue'
import TopBar from '@/components/organisms/TopBar.vue'
import AppShell from '@/components/templates/AppShell.vue'
import AgentsView from '@/components/views/AgentsView.vue'
import DashboardView from '@/components/views/DashboardView.vue'
import PullRequestsView from '@/components/views/PullRequestsView.vue'
import RepositoryView from '@/components/views/RepositoryView.vue'
import SettingsView from '@/components/views/SettingsView.vue'
import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { restoreSession, useSessionPersistence } from '@/composables/useSessionPersistence'
import { SETTINGS_SHORTCUT_KEY } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'

useRepositoryAutoRefresh()
useSessionPersistence()
const shell = useShellStore()
const settings = useSettingsStore()
const { activeView } = storeToRefs(shell)
const views = {
  home: DashboardView,
  repository: RepositoryView,
  pullRequests: PullRequestsView,
  agents: AgentsView,
  settings: SettingsView,
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== SETTINGS_SHORTCUT_KEY || !(event.metaKey || event.ctrlKey)) return
  event.preventDefault()
  shell.openSettings()
}

onMounted(async () => {
  window.addEventListener('keydown', onKeydown)
  if (await settings.load()) await restoreSession()
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
})

</script>

<template>
  <AppShell :edge-to-edge="activeView === 'repository' || activeView === 'settings'">
    <template #rail><NavigationRail /></template>
    <template #topbar><TopBar /></template>
    <component :is="views[activeView]" />
    <template #statusbar><StatusBar /></template>
  </AppShell>
</template>
