<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import { storeToRefs } from 'pinia'

import GcNavigationRail from '@/components/organisms/GcNavigationRail.vue'
import GcStatusBar from '@/components/organisms/GcStatusBar.vue'
import GcTopBar from '@/components/organisms/GcTopBar.vue'
import GcAppShell from '@/components/templates/GcAppShell.vue'
import GcAgentsView from '@/components/views/GcAgentsView.vue'
import GcDashboardView from '@/components/views/GcDashboardView.vue'
import GcPullRequestsView from '@/components/views/GcPullRequestsView.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import GcSettingsView from '@/components/views/GcSettingsView.vue'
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
  home: GcDashboardView,
  repository: GcRepositoryView,
  pullRequests: GcPullRequestsView,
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

function onMouseDown(event: MouseEvent): void {
  if (event.button !== 2 || editableTarget(event.target)) return
  event.preventDefault()
  window.getSelection()?.removeAllRanges()
}

onMounted(async () => {
  window.addEventListener('keydown', onKeydown)
  document.addEventListener('mousedown', onMouseDown, true)
  document.addEventListener('contextmenu', onContextMenu)
  if (await settings.load()) await restoreSession()
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  document.removeEventListener('mousedown', onMouseDown, true)
  document.removeEventListener('contextmenu', onContextMenu)
})

</script>

<template>
  <GcAppShell :edge-to-edge="activeView === 'repository' || activeView === 'settings'">
    <template #rail><GcNavigationRail /></template>
    <template #topbar><GcTopBar /></template>
    <component :is="views[activeView]" />
    <template #statusbar><GcStatusBar /></template>
  </GcAppShell>
</template>

<style>
button,
[role='button'] {
  user-select: none;
  -webkit-user-select: none;
}
</style>
