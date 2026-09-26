<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick, onBeforeUnmount, ref } from 'vue'
import type { ComponentPublicInstance } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcWorkspaceTab from '@/components/molecules/GcWorkspaceTab.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import type { TabDragRect } from '@/composables/useWorkspaceTabDrag'
import { useWorkspaceTabDrag } from '@/composables/useWorkspaceTabDrag'
import {
  DASHBOARD_TAB_ICON,
  NEW_TAB_ICON,
  NO_TAB_INDEX,
  PREVIOUS_TAB_OFFSET,
  TAB_MOVE_INDEX_OFFSET,
  WORKSPACE_TABS_LAYOUT_CLASSES,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_DROP_INDICATOR_CLASSES,
  WORKSPACE_TAB_ERROR_CLASSES,
  WORKSPACE_TAB_FIRST_INDEX,
  WORKSPACE_TAB_SEPARATOR_CLASSES,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import { useShellStore } from '@/stores/shell'
import type { TabId, WorkspaceTab } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'

const DASHBOARD_MEMBER_ID = 'dashboard'

const shell = useShellStore()
const workspace = useWorkspaceStore()
const { activeView } = storeToRefs(shell)
const { tabs, activeTabId } = storeToRefs(workspace)
const navigation = useRepositoryNavigation()
const { openRepository, opening, error: openError } = useOpenRepository()
const drag = useWorkspaceTabDrag()

const dashboardRef = ref<HTMLButtonElement | null>(null)
const stripRef = ref<HTMLDivElement | null>(null)
const tabRefs = new Map<TabId, InstanceType<typeof GcWorkspaceTab>>()

const orderedTabs = computed<WorkspaceTab[]>(() => {
  if (!drag.dragActive.value) return tabs.value
  const byId = drag.order.value.map((id) => workspace.tabFor(id))
  return byId.filter((tab): tab is WorkspaceTab => tab !== null && tab !== undefined)
})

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

function tabRects(): TabDragRect[] {
  const strip = stripRef.value
  if (strip === null) return []
  const rects: TabDragRect[] = []
  for (const element of strip.querySelectorAll<HTMLElement>('[data-tab-id]')) {
    const candidate = element.dataset.tabId
    if (candidate === undefined || workspace.tabFor(candidate) === null) continue
    const rect = element.getBoundingClientRect()
    rects.push({ id: candidate, left: rect.left, width: rect.width })
  }
  return rects
}

function onWindowPointerMove(event: PointerEvent): void {
  drag.move(event.clientX, event.clientY)
}

function detachWindowDragListeners(): void {
  window.removeEventListener('pointermove', onWindowPointerMove)
  window.removeEventListener('pointerup', onWindowPointerUp)
  window.removeEventListener('pointercancel', onWindowPointerUp)
}

function onWindowPointerUp(): void {
  const result = drag.end()
  detachWindowDragListeners()
  if (result !== null) workspace.moveTab(result.id, result.toIndex)
}

function onTabDragStart(tabId: TabId, event: PointerEvent): void {
  drag.begin(tabId, event.clientX, event.clientY, tabRects(), tabs.value.map((tab) => tab.id))
  window.addEventListener('pointermove', onWindowPointerMove)
  window.addEventListener('pointerup', onWindowPointerUp)
  window.addEventListener('pointercancel', onWindowPointerUp)
}

onBeforeUnmount(detachWindowDragListeners)

function moveTabByDelta(tabId: TabId, delta: number): void {
  const fromIndex = tabs.value.findIndex((tab) => tab.id === tabId)
  if (fromIndex === NO_TAB_INDEX) return
  const moved = workspace.moveTab(tabId, fromIndex + delta)
  if (moved) void nextTick(() => focusTab(tabId))
}

function showSeparatorBefore(index: number): boolean {
  if (index === WORKSPACE_TAB_FIRST_INDEX || drag.dragActive.value) return false
  const tab = orderedTabs.value[index]
  const previous = orderedTabs.value[index - TAB_MOVE_INDEX_OFFSET]
  if (tab === undefined || previous === undefined) return false
  return !isTabCurrent(tab.id) && !isTabCurrent(previous.id)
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
    <div ref="stripRef" class="flex min-w-0 flex-1 overflow-x-auto">
      <template v-for="(tab, index) in orderedTabs" :key="tab.id">
        <div
          v-if="drag.dragActive.value && drag.draggingId.value === tab.id"
          data-ui="workspace-tab-drop-indicator"
          :class="WORKSPACE_TAB_DROP_INDICATOR_CLASSES"
        />
        <div
          v-if="showSeparatorBefore(index)"
          data-ui="workspace-tab-separator"
          :class="WORKSPACE_TAB_SEPARATOR_CLASSES"
        />
        <GcWorkspaceTab
          :ref="(instance) => setTabRef(tab.id, instance)"
          :tab="tab"
          :current="isTabCurrent(tab.id)"
          :dragging="drag.dragActive.value && drag.draggingId.value === tab.id"
          :drag-offset-x="drag.draggingId.value === tab.id ? drag.offsetX.value : 0"
          @select="selectTab(tab.id)"
          @close="closeTab(tab.id)"
          @move="moveTabByDelta(tab.id, $event)"
          @dragstart="onTabDragStart(tab.id, $event)"
        />
      </template>
    </div>
    <button
      type="button"
      data-ui="workspace-tab-new"
      :title="WORKSPACE_TAB_COPY.newTabLabel"
      :aria-label="WORKSPACE_TAB_COPY.newTabLabel"
      :disabled="opening"
      class="flex h-gc-24 w-gc-24 shrink-0 items-center justify-center self-center rounded-gc-4 bg-transparent text-tx3 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
      @click="() => openRepository()"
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
