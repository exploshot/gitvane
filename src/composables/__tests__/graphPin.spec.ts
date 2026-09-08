import { beforeEach, describe, expect, it } from 'vitest'

import { clearGraphPins, graphPinFor, reconcileGraphPin, seedGraphPin, toggleGraphPin, withGraphPin } from '@/composables/graphPin'
import type { WorktreeViewState } from '@/types/generated/bindings'

const WORKTREE_PATH = '/tmp/next-git-gui'
const OTHER_PATH = '/tmp/next-git-gui-other'
const MAIN_REF = 'refs/heads/main'
const FEATURE_REF = 'refs/heads/feature'

function viewState(worktreePath: string): WorktreeViewState {
  return {
    worktreePath,
    surface: 'history',
    search: '',
    explorerQuery: '',
    graphReveal: null,
    selectedSha: null,
    workingPath: null,
    workingRowKey: null,
    workingComparison: 'workdirToIndex',
    inspection: null,
    layout: {
      explorerWidth: 0,
      inspectorWidth: 0,
      diffHeight: 0,
      explorerCollapsed: false,
      inspectorCollapsed: false,
      diffClosed: false,
    },
  }
}

describe('graphPin', () => {
  beforeEach(() => { clearGraphPins() })

  it('scopes the pinned ref to one worktree path', () => {
    toggleGraphPin(WORKTREE_PATH, MAIN_REF)
    expect(graphPinFor(WORKTREE_PATH)).toBe(MAIN_REF)
    expect(graphPinFor(OTHER_PATH)).toBeNull()
    expect(graphPinFor(null)).toBeNull()
  })

  it('clears the pin when the same ref is toggled again and replaces a different one', () => {
    toggleGraphPin(WORKTREE_PATH, MAIN_REF)
    toggleGraphPin(WORKTREE_PATH, MAIN_REF)
    expect(graphPinFor(WORKTREE_PATH)).toBeNull()
    toggleGraphPin(WORKTREE_PATH, MAIN_REF)
    toggleGraphPin(WORKTREE_PATH, FEATURE_REF)
    expect(graphPinFor(WORKTREE_PATH)).toBe(FEATURE_REF)
  })

  it('drops a pin whose ref no longer exists and keeps one that still does', () => {
    toggleGraphPin(WORKTREE_PATH, FEATURE_REF)
    const available = [MAIN_REF, FEATURE_REF]
    expect(available.length).toBeGreaterThan(0)
    reconcileGraphPin(WORKTREE_PATH, available)
    expect(graphPinFor(WORKTREE_PATH)).toBe(FEATURE_REF)
    reconcileGraphPin(WORKTREE_PATH, [MAIN_REF])
    expect(graphPinFor(WORKTREE_PATH)).toBeNull()
  })

  it('round-trips the pin through the persisted view state without desyncing the path', () => {
    toggleGraphPin(WORKTREE_PATH, MAIN_REF)
    const captured = withGraphPin(viewState(WORKTREE_PATH))
    expect(captured.pinnedRef).toBe(MAIN_REF)
    expect(captured.worktreePath).toBe(WORKTREE_PATH)
    expect(withGraphPin(viewState(OTHER_PATH)).pinnedRef).toBeNull()

    clearGraphPins()
    expect(graphPinFor(WORKTREE_PATH)).toBeNull()
    seedGraphPin(WORKTREE_PATH, captured.pinnedRef ?? null)
    expect(graphPinFor(WORKTREE_PATH)).toBe(MAIN_REF)
    expect(withGraphPin(viewState(WORKTREE_PATH)).pinnedRef).toBe(MAIN_REF)

    seedGraphPin(WORKTREE_PATH, null)
    expect(graphPinFor(WORKTREE_PATH)).toBeNull()
    expect(withGraphPin(viewState(WORKTREE_PATH)).pinnedRef).toBeNull()
  })
})
