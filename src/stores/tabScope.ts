import type { TabId } from '@/stores/workspace'

export interface TabScopeSlice<State, Handles> {
  state: State
  handles: Handles
}

export interface LiveTabOwner {
  tabId: TabId | null
  path: string
  loadGeneration: number
}

export interface LiveTabOwnerSlice {
  state: { repoPath: string | null }
  handles: { loadGeneration: number }
}

export function registerTabSlice<State, Handles>(
  tabId: TabId,
  activeTabId: TabId | null,
  tabStates: Record<TabId, State>,
  tabHandles: Record<TabId, Handles>,
  initialState: () => State,
  initialHandles: () => Handles,
  setActiveTabId: (id: TabId) => void,
): boolean {
  if (activeTabId === tabId || tabStates[tabId] !== undefined) return false
  if (activeTabId === null) {
    setActiveTabId(tabId)
    return true
  }
  tabStates[tabId] = initialState()
  tabHandles[tabId] = initialHandles()
  return true
}

export function activateTabSlice<State, Handles>(
  tabId: TabId,
  activeTabId: TabId | null,
  tabStates: Record<TabId, State>,
  tabHandles: Record<TabId, Handles>,
  active: TabScopeSlice<State, Handles>,
  snapshotState: (source: State) => State,
  snapshotHandles: (source: Handles) => Handles,
  applyState: (target: State, source: State) => void,
  applyHandles: (target: Handles, source: Handles) => void,
  setActiveTabId: (id: TabId) => void,
): boolean {
  if (activeTabId === tabId) return true
  const incomingState = tabStates[tabId]
  const incomingHandles = tabHandles[tabId]
  if (incomingState === undefined || incomingHandles === undefined) return false
  if (activeTabId !== null) {
    tabStates[activeTabId] = snapshotState(active.state)
    tabHandles[activeTabId] = snapshotHandles(active.handles)
  }
  setActiveTabId(tabId)
  applyState(active.state, incomingState)
  applyHandles(active.handles, incomingHandles)
  delete tabStates[tabId]
  delete tabHandles[tabId]
  return true
}

export function isLiveTabOwner(
  owner: LiveTabOwner,
  resolveTab: (tabId: TabId | null) => LiveTabOwnerSlice | null,
): boolean {
  const tab = resolveTab(owner.tabId)
  return tab !== null && tab.state.repoPath === owner.path
    && tab.handles.loadGeneration === owner.loadGeneration
}
