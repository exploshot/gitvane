<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import { storeToRefs } from 'pinia'

import GcNavigationRail from '@/components/organisms/GcNavigationRail.vue'
import GcToastHost from '@/components/organisms/GcToastHost.vue'
import GcStatusBar from '@/components/organisms/GcStatusBar.vue'
import GcTopBar from '@/components/organisms/GcTopBar.vue'
import GcAppShell from '@/components/templates/GcAppShell.vue'
import GcAgentsView from '@/components/views/GcAgentsView.vue'
import GcDashboardView from '@/components/views/GcDashboardView.vue'
import GcPullRequestsView from '@/components/views/GcPullRequestsView.vue'
import GcReviewWorkspaceView from '@/components/views/GcReviewWorkspaceView.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import GcSettingsView from '@/components/views/GcSettingsView.vue'
import { useRemoteConnectionsWindow } from '@/composables/useRemoteConnectionsWindow'
import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { restoreSession, useSessionPersistence } from '@/composables/useSessionPersistence'
import { SETTINGS_SHORTCUT_KEY } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'

useRepositoryAutoRefresh()
useRemoteConnectionsWindow()
useSessionPersistence()
const shell = useShellStore()
const settings = useSettingsStore()
const { activeView } = storeToRefs(shell)
const views = {
  home: GcDashboardView,
  repository: GcRepositoryView,
  pullRequests: GcPullRequestsView,
  review: GcReviewWorkspaceView,
  agents: GcAgentsView,
  settings: GcSettingsView,
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== SETTINGS_SHORTCUT_KEY || !(event.metaKey || event.ctrlKey)) return
  event.preventDefault()
  shell.openSettings()
}

function editableTarget(target: EventTarget | null): boolean {
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return true
  return target instanceof HTMLElement && target.isContentEditable
}

function onContextMenu(event: MouseEvent): void {
  if (editableTarget(event.target)) return
  event.preventDefault()
}

onMounted(async () => {
  window.addEventListener('keydown', onKeydown)
  document.addEventListener('contextmenu', onContextMenu)
  if (await settings.load()) await restoreSession()
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  document.removeEventListener('contextmenu', onContextMenu)
})

</script>

<template>
  <GcAppShell :edge-to-edge="activeView !== 'agents' && activeView !== 'settings'">
    <template #rail><GcNavigationRail /></template>
    <template #topbar><GcTopBar /></template>
    <component :is="views[activeView]" />
    <template #statusbar><GcStatusBar /></template>
  </GcAppShell>
  <GcToastHost />
</template>

