<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { REPOSITORY_COPY } from '@/constants/copy'
import { storeToRefs } from 'pinia'
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import type { ComponentPublicInstance } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcWorkspaceTab from '@/components/molecules/GcWorkspaceTab.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import type { TabDragRect } from '@/composables/useWorkspaceTabDrag'
import { useWorkspaceTabDrag } from '@/composables/useWorkspaceTabDrag'
import { workspaceTabDisplayLabel } from '@/composables/workspaceTabPresentation'
import { CLOSE_TAB_SHORTCUT, matchesKeyboardShortcut, NEW_TAB_SHORTCUT } from '@/constants/keyboardShortcuts'
import {
  DASHBOARD_TAB_ICON,
  NEW_TAB_ICON,
  NO_TAB_INDEX,
  PREVIOUS_TAB_OFFSET,
  WORKSPACE_TABS_LAYOUT_CLASSES,
  WORKSPACE_TAB_STRIP_CLASSES,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import { useShellStore } from '@/stores/shell'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { TabId, WorkspaceTab } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'

const DASHBOARD_MEMBER_ID = 'dashboard'

const shell = useShellStore()
const workspace = useWorkspaceStore()
const connections = useRemoteConnectionsStore()
const { activeView } = storeToRefs(shell)
const { tabs, activeTabId } = storeToRefs(workspace)
const navigation = useRepositoryNavigation()
const { openRepository, opening, error: openError } = useOpenRepository()
const drag = useWorkspaceTabDrag()

const dashboardRef = ref<HTMLButtonElement | null>(null)
const stripRef = ref<HTMLDivElement | null>(null)
const tabRefs = new Map<TabId, InstanceType<typeof GcWorkspaceTab>>()

let activePointerId: number | null = null
let suppressPointerClick = false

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

function tabDisplayLabel(tab: WorkspaceTab): string {
  return workspaceTabDisplayLabel(tab, connections.recordFor(tab.repoPath))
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
  cancelDrag()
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
  if (event.pointerId !== activePointerId) return
  drag.move(event.clientX, event.clientY)
  if (drag.dragActive.value) {
    event.preventDefault()
    suppressPointerClick = true
  }
}

function detachWindowDragListeners(): void {
  window.removeEventListener('pointermove', onWindowPointerMove)
  window.removeEventListener('pointerup', onWindowPointerUp)
  window.removeEventListener('pointercancel', onWindowPointerCancel)
  window.removeEventListener('blur', cancelDrag)
  window.removeEventListener('resize', cancelDrag)
  window.removeEventListener('keydown', onWindowKeydown)
  activePointerId = null
}

function onWindowPointerUp(event: PointerEvent): void {
  if (event.pointerId !== activePointerId) return
  const result = drag.end()
  detachWindowDragListeners()
  if (result !== null) workspace.moveTab(result.id, result.toIndex)
}

function cancelDrag(): void {
  drag.cancel()
  detachWindowDragListeners()
}

function onWindowPointerCancel(event: PointerEvent): void {
  if (event.pointerId === activePointerId) cancelDrag()
}

function onWindowKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  event.preventDefault()
  cancelDrag()
}

function onClickCapture(event: MouseEvent): void {
  if (!suppressPointerClick || event.detail === 0) return
  suppressPointerClick = false
  event.preventDefault()
  event.stopPropagation()
}

function onTabDragStart(tabId: TabId, event: PointerEvent): void {
  if (activePointerId !== null) return
  activePointerId = event.pointerId
  drag.begin(tabId, event.clientX, event.clientY, tabRects(), tabs.value.map((tab) => tab.id))
  window.addEventListener('pointermove', onWindowPointerMove, { passive: false })
  window.addEventListener('pointerup', onWindowPointerUp)
  window.addEventListener('pointercancel', onWindowPointerCancel)
  window.addEventListener('blur', cancelDrag)
  window.addEventListener('resize', cancelDrag)
  window.addEventListener('keydown', onWindowKeydown)
}

onBeforeUnmount(cancelDrag)

function onTabShortcut(event: KeyboardEvent): void {
  if (matchesKeyboardShortcut(event, NEW_TAB_SHORTCUT)) {
    event.preventDefault()
    if (!opening.value) void openRepository()
    return
  }
  if (!matchesKeyboardShortcut(event, CLOSE_TAB_SHORTCUT)) return
  event.preventDefault()
  if (activeTabId.value !== null && !isDashboardCurrent() && activeView.value !== 'settings') closeTab(activeTabId.value)
}

onMounted(() => window.addEventListener('keydown', onTabShortcut))
onBeforeUnmount(() => window.removeEventListener('keydown', onTabShortcut))

function moveTabByDelta(tabId: TabId, delta: number): void {
  cancelDrag()
  const fromIndex = tabs.value.findIndex((tab) => tab.id === tabId)
  if (fromIndex === NO_TAB_INDEX) return
  const moved = workspace.moveTab(tabId, fromIndex + delta)
  if (moved) void nextTick(() => focusTab(tabId))
}
</script>

<template>
  <nav
    :aria-label="WORKSPACE_TAB_COPY.openWorkspacesLabel"
    :class="WORKSPACE_TABS_LAYOUT_CLASSES"
    @pointerdown.capture="suppressPointerClick = false"
    @click.capture="onClickCapture"
  >
    <button
      ref="dashboardRef"
      type="button"
      data-ui="workspace-tab-dashboard"
      :data-member-id="DASHBOARD_MEMBER_ID"
      :aria-current="isDashboardCurrent() ? 'true' : undefined"
      :class="isDashboardCurrent() ? WORKSPACE_TAB_SURFACE_CLASSES.current : WORKSPACE_TAB_SURFACE_CLASSES.inactive"
      class="flex h-full shrink-0 items-center gap-[var(--gc-shell-tab-gap)] border px-[var(--gc-shell-tab-padding-x)] text-gc-12 font-medium focus-visible:outline focus-visible:outline-ac"
      @click="selectDashboard"
    >
      <GcIcon :name="DASHBOARD_TAB_ICON" size="branch" />
      {{ WORKSPACE_TAB_COPY.dashboardLabel }}
    </button>
    <GcMenuButton
      v-if="tabs.length > 0"
      data-ui="workspace-tab-menu"
      class="shrink-0"
      :label="WORKSPACE_TAB_COPY.tabMenuLabel"
      trigger-class="h-gc-32 w-gc-32 shrink-0 rounded-gc-7 text-tx2 hover:bg-elev"
      panel-class="min-w-gc-238"
      align="start"
    >
      <GcIcon name="moreHorizontal" size="branch" />
      <template #panel>
        <button
          v-for="tab in tabs"
          :key="tab.id"
          type="button"
          role="menuitem"
          :data-tab-id="tab.id"
          :aria-current="isTabCurrent(tab.id) ? 'true' : undefined"
          :title="tabDisplayLabel(tab)"
          class="block w-full min-w-0 rounded-gc-4 px-gc-8 py-gc-6 text-left text-gc-12 break-words hover:bg-elev focus-visible:outline focus-visible:outline-ac"
          @click="selectTab(tab.id)"
        >
          <span>{{ tabDisplayLabel(tab) }}</span>
          <span v-if="!tab.available" class="ml-gc-8 text-tx3">{{ WORKSPACE_TAB_COPY.unavailableLabel }}</span>
        </button>
      </template>
    </GcMenuButton>
    <div ref="stripRef" :class="WORKSPACE_TAB_STRIP_CLASSES" @scroll="cancelDrag">
      <template v-for="tab in tabs" :key="tab.id">
        <GcWorkspaceTab
          :ref="(instance) => setTabRef(tab.id, instance)"
          :tab="tab"
          :current="isTabCurrent(tab.id)"
          :dragging="drag.dragActive.value && drag.draggingId.value === tab.id"
          :reordering="drag.dragActive.value"
          :drag-offset-x="drag.displacementFor(tab.id)"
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
      class="flex h-gc-32 w-gc-32 shrink-0 items-center justify-center self-center rounded-gc-7 bg-transparent text-tx2 hover:bg-elev focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
      @click="() => openRepository()"
    >
      <GcIcon :name="NEW_TAB_ICON" size="branch" />
    </button>
    <p v-if="openError === REPOSITORY_COPY.invalidSelection" role="alert" data-ui="workspace-tab-error">{{ openError }}</p>
    <GcMessageRelay v-else-if="openError !== null" :message="openError" />
  </nav>
</template>

<style scoped>
.workspace-tab-strip { scrollbar-width: thin; scrollbar-color: var(--gc-bd2) transparent; }
</style>
