<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcIssueHoverWorkspace from '@/components/organisms/GcIssueHoverWorkspace.vue'
import GcKeyboardShortcutsModal from '@/components/organisms/GcKeyboardShortcutsModal.vue'
import GcHistoryPurgeWizard from '@/components/organisms/GcHistoryPurgeWizard.vue'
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
import { useLocalCloneWindow } from '@/composables/useLocalCloneWindow'
import { useCredentialWarnings } from '@/composables/useCredentialWarnings'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import { usePullRequestFactRefresh } from '@/composables/usePullRequestFactRefresh'
import { usePullRequestInboxAutoRefresh } from '@/composables/usePullRequestInboxAutoRefresh'
import { useRemoteConnectionsWindow } from '@/composables/useRemoteConnectionsWindow'
import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { restoreSession, useSessionPersistence } from '@/composables/useSessionPersistence'
import { useWorktreeViewPersistenceStore } from '@/stores/worktreeViewPersistence'
import { matchesKeyboardShortcut, OPEN_SETTINGS_SHORTCUT, OPEN_SHORTCUTS_MODAL_SHORTCUT, VIEW_SHORTCUTS, ZOOM_IN_SHORTCUT, ZOOM_OUT_SHORTCUT, ZOOM_RESET_SHORTCUT } from '@/constants/keyboardShortcuts'
import { DEFAULT_INTERFACE_SCALE_PERCENT, INTERFACE_SCALE_STEP_PERCENT, MAX_INTERFACE_SCALE_PERCENT, MIN_INTERFACE_SCALE_PERCENT } from '@/constants/settings'
import { useAgentBusStore } from '@/stores/agentBus'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'
import { useProvidersStore } from '@/stores/providers'
import { PROVIDER_ACCOUNTS_RESTORED_EVENT } from '@/constants/providers'
import { useShellStore } from '@/stores/shell'
import { useMessagesStore } from '@/stores/messages'
import { WINDOW_CHROME_COPY } from '@/constants/windowChrome'
import { getGuiBusPrincipal } from '@/api/agentBus'
import type { BusPrincipalId } from '@/types/generated/bindings'

useRepositoryAutoRefresh()
useRemoteConnectionsWindow()
useLocalCloneWindow()
useCredentialWarnings()
useSessionPersistence()
usePullRequestInboxAutoRefresh()
const agentBus = useAgentBusStore()
const dependencyInsights = useDependencyInsightsStore()
dependencyInsights.startCorpusEvents()
const factRefreshReady = usePullRequestFactRefresh()
const shell = useShellStore()
const messages = useMessagesStore()
const viewPersistence = useWorktreeViewPersistenceStore()
function reportWindowFailure(failure: { edge: string; message: string; retry: () => Promise<void> }): void {
  messages.add({ key: `window:resize:${failure.edge}`, severity: 'error', source: WINDOW_CHROME_COPY.controls,
    text: failure.message, action: { label: WINDOW_CHROME_COPY.retry, run: failure.retry } })
}
const settings = useSettingsStore()
const providers = useProvidersStore()
watch(() => providers.accountChangeRevision, () => { void bootstrapProviderAccounts(true) })
settings.initializeAppearance()
const recentRepositories = useRecentRepositories()
const { activeView, shortcutsModalOpen } = storeToRefs(shell)
const busPrincipalId = ref<BusPrincipalId | null>(null)
const views = {
  home: GcDashboardView,
  repository: GcRepositoryView,
  pullRequests: GcPullRequestsView,
  review: GcReviewWorkspaceView,
  agents: GcAgentsView,
  settings: GcSettingsView,
}
let stopCloseRequest: (() => void) | null = null
let stopAccountRestoration: (() => void) | null = null
let mounted = false

async function refreshRestoredAccounts(): Promise<void> {
  try {
    await bootstrapProviderAccounts(true)
  } finally {
    if (mounted) providers.accountRestorationRevision += 1
  }
}

function onKeydown(event: KeyboardEvent): void {
  if (matchesKeyboardShortcut(event, ZOOM_IN_SHORTCUT)) {
    event.preventDefault()
    if (settings.loaded) void settings.setInterfaceScalePercent(Math.min(MAX_INTERFACE_SCALE_PERCENT, settings.interfaceScalePercent + INTERFACE_SCALE_STEP_PERCENT))
    return
  }
  if (matchesKeyboardShortcut(event, ZOOM_OUT_SHORTCUT)) {
    event.preventDefault()
    if (settings.loaded) void settings.setInterfaceScalePercent(Math.max(MIN_INTERFACE_SCALE_PERCENT, settings.interfaceScalePercent - INTERFACE_SCALE_STEP_PERCENT))
    return
  }
  if (matchesKeyboardShortcut(event, ZOOM_RESET_SHORTCUT)) {
    event.preventDefault()
    if (settings.loaded) void settings.setInterfaceScalePercent(DEFAULT_INTERFACE_SCALE_PERCENT)
    return
  }
  if (matchesKeyboardShortcut(event, OPEN_SETTINGS_SHORTCUT)) {
    event.preventDefault()
    shell.openSettings()
    return
  }
  if (matchesKeyboardShortcut(event, OPEN_SHORTCUTS_MODAL_SHORTCUT)) {
    event.preventDefault()
    shortcutsModalOpen.value = true
    return
  }
  const target = VIEW_SHORTCUTS.find(entry => matchesKeyboardShortcut(event, entry.shortcut))
  if (target === undefined) return
  event.preventDefault()
  if (target.view === 'repository' && !shell.repositoryOpen) return
  shell.navigate({ view: target.view, surface: shell.repositorySurface })
}

function closeShortcutsModal(): void {
  shortcutsModalOpen.value = false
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
  mounted = true
  window.addEventListener('keydown', onKeydown)
  document.addEventListener('contextmenu', onContextMenu)
  void (async () => {
    await recentRepositories.load()
    if (await settings.load()) await restoreSession()
  })()
  if (isTauri()) {
    void getGuiBusPrincipal().then(id => { busPrincipalId.value = id }).catch(reason => { console.error(reason) })
    try {
      const stop = await listen(PROVIDER_ACCOUNTS_RESTORED_EVENT, () => { void refreshRestoredAccounts() })
      if (mounted) stopAccountRestoration = stop
      else stop()
    } catch (reason) { console.error(reason) }
  }
  await factRefreshReady
  void refreshRestoredAccounts()
})

onMounted(async () => {
  if (!isTauri()) return
  const stop = await getCurrentWindow().onCloseRequested(() => {
    agentBus.stop()
    void viewPersistence.flushOnClose()
  })
  if (mounted) stopCloseRequest = stop
  else stop()
})

onBeforeUnmount(() => {
  dependencyInsights.stopCorpusEvents()
  agentBus.stop()
  mounted = false
  window.removeEventListener('keydown', onKeydown)
  document.removeEventListener('contextmenu', onContextMenu)
  stopCloseRequest?.()
  stopAccountRestoration?.()
})

</script>

<template>
  <GcAppShell :edge-to-edge="activeView !== 'agents' && activeView !== 'settings'" @window-failure="reportWindowFailure" @window-success="messages.dismissKey(`window:resize:${$event}`)">
    <template #rail><GcNavigationRail /></template>
    <template #topbar><GcTopBar /></template>
    <GcIssueHoverWorkspace :view="activeView">
      <GcAgentsView v-if="activeView === 'agents'" :bus-principal-id="busPrincipalId" />
      <component :is="views[activeView]" v-else />
    </GcIssueHoverWorkspace>
    <template #statusbar><GcStatusBar /></template>
  </GcAppShell>
  <GcToastHost />
  <GcHistoryPurgeWizard />
  <GcKeyboardShortcutsModal :open="shortcutsModalOpen" @close="closeShortcutsModal" />
</template>
