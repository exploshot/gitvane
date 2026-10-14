import { afterAll, describe, expect, it } from 'vitest'

import type { TabId } from '@/stores/workspace'
import { activateTabSlice, isLiveTabOwner, registerTabSlice } from '@/stores/tabScope'

interface State {
  repoPath: string
}

interface Handles {
  loadGeneration: number
}

const FIRST_TAB: TabId = 'first'
const SECOND_TAB: TabId = 'second'
const FIRST_PATH = '/repositories/first'
const SECOND_PATH = '/repositories/second'

let exercisedScenarios = 0

function initialState(): State {
  return { repoPath: '' }
}

function initialHandles(): Handles {
  return { loadGeneration: 0 }
}

function snapshotState(source: State): State {
  return { ...source }
}

function snapshotHandles(source: Handles): Handles {
  return { ...source }
}

function applyState(target: State, source: State): void {
  target.repoPath = source.repoPath
}

function applyHandles(target: Handles, source: Handles): void {
  target.loadGeneration = source.loadGeneration
}

describe('tab scope helpers', () => {
  afterAll(() => {
    expect(exercisedScenarios).toBeGreaterThanOrEqual(3)
  })

  it('activates a registered tab while preserving the outgoing slice', () => {
    exercisedScenarios += 1
    let activeTabId: TabId | null = null
    const tabStates: Record<TabId, State> = {}
    const tabHandles: Record<TabId, Handles> = {}
    const active = { state: { repoPath: FIRST_PATH }, handles: { loadGeneration: 4 } }
    const setActiveTabId = (id: TabId): void => { activeTabId = id }

    expect(registerTabSlice(FIRST_TAB, activeTabId, tabStates, tabHandles,
      initialState, initialHandles, setActiveTabId)).toBe(true)
    expect(registerTabSlice(SECOND_TAB, activeTabId, tabStates, tabHandles,
      initialState, initialHandles, setActiveTabId)).toBe(true)
    tabStates[SECOND_TAB].repoPath = SECOND_PATH
    tabHandles[SECOND_TAB].loadGeneration = 7

    expect(activateTabSlice(SECOND_TAB, FIRST_TAB, tabStates, tabHandles, active,
      snapshotState, snapshotHandles, applyState, applyHandles, setActiveTabId)).toBe(true)

    expect(activeTabId).toBe(SECOND_TAB)
    expect(active.state.repoPath).toBe(SECOND_PATH)
    expect(active.handles.loadGeneration).toBe(7)
    expect(tabStates[FIRST_TAB].repoPath).toBe(FIRST_PATH)
    expect(tabHandles[FIRST_TAB].loadGeneration).toBe(4)
    expect(tabStates[SECOND_TAB]).toBeUndefined()
    expect(tabHandles[SECOND_TAB]).toBeUndefined()
  })

  it('restores handle generations after activating away and back', () => {
    exercisedScenarios += 1
    let activeTabId: TabId | null = FIRST_TAB
    const tabStates: Record<TabId, State> = { [SECOND_TAB]: { repoPath: SECOND_PATH } }
    const tabHandles: Record<TabId, Handles> = { [SECOND_TAB]: { loadGeneration: 12 } }
    const active = { state: { repoPath: FIRST_PATH }, handles: { loadGeneration: 9 } }
    const setActiveTabId = (id: TabId): void => { activeTabId = id }

    activateTabSlice(SECOND_TAB, activeTabId, tabStates, tabHandles, active,
      snapshotState, snapshotHandles, applyState, applyHandles, setActiveTabId)
    expect(active.handles.loadGeneration).toBe(12)
    active.handles.loadGeneration = 15

    activateTabSlice(FIRST_TAB, activeTabId, tabStates, tabHandles, active,
      snapshotState, snapshotHandles, applyState, applyHandles, setActiveTabId)
    expect(activeTabId).toBe(FIRST_TAB)
    expect(active.state.repoPath).toBe(FIRST_PATH)
    expect(active.handles.loadGeneration).toBe(9)
    expect(tabHandles[SECOND_TAB].loadGeneration).toBe(15)
  })

  it('rejects an owner result after its tab resolves to a replacement repository', () => {
    exercisedScenarios += 1
    const owner = { tabId: FIRST_TAB, path: FIRST_PATH, loadGeneration: 3 }
    const original = {
      state: { repoPath: FIRST_PATH },
      handles: { loadGeneration: 3 },
    }
    const replacement = {
      state: { repoPath: SECOND_PATH },
      handles: { loadGeneration: 3 },
    }
    let current = original
    let appliedResults = 0
    const resolveTab = (tabId: TabId | null) => tabId === FIRST_TAB ? current : null
    const applyOwnerResult = (): void => {
      if (isLiveTabOwner(owner, resolveTab)) appliedResults += 1
    }

    expect(isLiveTabOwner(owner, resolveTab)).toBe(true)
    applyOwnerResult()
    expect(appliedResults).toBe(1)

    current = replacement
    expect(isLiveTabOwner(owner, resolveTab)).toBe(false)
    applyOwnerResult()
    expect(appliedResults).toBe(1)
  })
})
