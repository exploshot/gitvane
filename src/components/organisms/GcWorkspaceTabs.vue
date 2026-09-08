<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { nextTick, ref } from 'vue'
import type { ComponentPublicInstance } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcWorkspaceTab from '@/components/molecules/GcWorkspaceTab.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import {
  DASHBOARD_TAB_ICON,
  NEW_TAB_ICON,
  PREVIOUS_TAB_OFFSET,
  WORKSPACE_TABS_LAYOUT_CLASSES,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_ERROR_CLASSES,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import { useShellStore } from '@/stores/shell'
import type { TabId } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'

const DASHBOARD_MEMBER_ID = 'dashboard'

const shell = useShellStore()
const workspace = useWorkspaceStore()
const { activeView } = storeToRefs(shell)
const { tabs, activeTabId } = storeToRefs(workspace)
const navigation = useRepositoryNavigation()
const { openRepository, opening, error: openError } = useOpenRepository()

const dashboardRef = ref<HTMLButtonElement | null>(null)
const tabRefs = new Map<TabId, InstanceType<typeof GcWorkspaceTab>>()

function setTabRef(tabId: TabId, instance: Element | ComponentPublicInstance | null): void {
  if (instance === null) {
    tabRefs.delete(tabId)
    return
  }
  tabRefs.set(tabId, instance as InstanceType<typeof GcWorkspaceTab>)
}

function isDashboardCurrent(): boolean {
  return activeView.value === 'home'
}

function isTabCurrent(tabId: TabId): boolean {
  return activeTabId.value === tabId && activeView.value === (workspace.tabFor(tabId)?.kind === 'review' ? 'review' : 'repository')
}

function selectDashboard(): void {
  shell.navigate({ view: 'home', surface: shell.repositorySurface })
}

function selectTab(tabId: TabId): void {
  navigation.activateTab(tabId)
}

function focusDashboard(): void {
  dashboardRef.value?.focus()
}

function focusTab(tabId: TabId): void {
  tabRefs.get(tabId)?.focus()
}

function focusSuccessorAfterClose(closedIndex: number): void {
  const successor = tabs.value[closedIndex] ?? tabs.value[closedIndex - PREVIOUS_TAB_OFFSET] ?? null
  if (successor === null) {
    focusDashboard()
    return
  }
  focusTab(successor.id)
}

function closeTab(tabId: TabId): void {
  const closedIndex = tabs.value.findIndex((tab) => tab.id === tabId)
  navigation.closeTab(tabId)
  void nextTick(() => focusSuccessorAfterClose(closedIndex))
}
</script>

<template>
  <nav
    :aria-label="WORKSPACE_TAB_COPY.openWorkspacesLabel"
    :class="WORKSPACE_TABS_LAYOUT_CLASSES"
  >
    <button
      ref="dashboardRef"
      type="button"
      data-ui="workspace-tab-dashboard"
      :data-member-id="DASHBOARD_MEMBER_ID"
      :aria-current="isDashboardCurrent() ? 'true' : undefined"
      :class="isDashboardCurrent() ? WORKSPACE_TAB_SURFACE_CLASSES.current : WORKSPACE_TAB_SURFACE_CLASSES.inactive"
      class="flex h-full shrink-0 items-center gap-[var(--gc-shell-tab-gap)] border-b-2 px-[var(--gc-shell-tab-padding-x)] text-gc-12 focus-visible:outline focus-visible:outline-ac"
      @click="selectDashboard"
    >
      <GcIcon :name="DASHBOARD_TAB_ICON" size="branch" />
      {{ WORKSPACE_TAB_COPY.dashboardLabel }}
    </button>
    <div class="flex min-w-0 flex-1 overflow-x-auto">
      <GcWorkspaceTab
        v-for="tab in tabs"
        :key="tab.id"
        :ref="(instance) => setTabRef(tab.id, instance)"
        :tab="tab"
        :current="isTabCurrent(tab.id)"
        @select="selectTab(tab.id)"
        @close="closeTab(tab.id)"
      />
    </div>
    <button
      type="button"
      data-ui="workspace-tab-new"
      :title="WORKSPACE_TAB_COPY.newTabLabel"
      :aria-label="WORKSPACE_TAB_COPY.newTabLabel"
      :disabled="opening"
      class="flex h-gc-24 w-gc-24 shrink-0 items-center justify-center self-center rounded-gc-4 bg-transparent text-tx3 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
      @click="openRepository"
    >
      <GcIcon :name="NEW_TAB_ICON" size="branch" />
    </button>
    <p
      v-if="openError !== null"
      role="alert"
      data-ui="workspace-tab-error"
      :title="openError"
      :class="WORKSPACE_TAB_ERROR_CLASSES"
    >
      {{ openError }}
    </p>
  </nav>
</template>
