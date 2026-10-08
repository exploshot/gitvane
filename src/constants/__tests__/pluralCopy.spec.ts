import { describe, expect, it } from 'vitest'

import { AGENT_WORKBENCH_COPY } from '@/constants/agentRuns'
import { GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import { LINE_SELECTION_COPY } from '@/constants/lineSelection'

describe('pluralised counts', () => {
  it('agrees the file count in uncommitted-row titles', () => {
    const titles = [
      GRAPH_WORKSPACE_COPY.conflicted, GRAPH_WORKSPACE_COPY.modified,
      GRAPH_WORKSPACE_COPY.added, GRAPH_WORKSPACE_COPY.deleted,
    ]
    expect(titles).toHaveLength(4)
    const [conflicted, modified, added, deleted] = titles
    expect(conflicted?.(1)).toBe('1 conflicted file')
    expect(modified?.(2)).toBe('2 modified files')
    expect(added?.(1)).toBe('1 added file')
    expect(deleted?.(3)).toBe('3 deleted files')
  })

  it('agrees the selected line count', () => {
    expect(LINE_SELECTION_COPY.selected(1)).toBe('1 line selected')
    expect(LINE_SELECTION_COPY.selected(3)).toBe('3 lines selected')
  })

  it('agrees the recorded history counts', () => {
    expect(AGENT_WORKBENCH_COPY.partialArtifacts(1)).toContain('first 1 recorded artifact;')
    expect(AGENT_WORKBENCH_COPY.partialArtifacts(2)).toContain('first 2 recorded artifacts;')
    expect(AGENT_WORKBENCH_COPY.partialSteps(1)).toContain('first 1 recorded step;')
    expect(AGENT_WORKBENCH_COPY.partialSteps(2)).toContain('first 2 recorded steps;')
  })
})
