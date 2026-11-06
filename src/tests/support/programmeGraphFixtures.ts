import { programmePr } from '@/tests/support/programmeFixtures'
import type { ProgrammeDependency, ProgrammeGraphSnapshot } from '@/types/generated/bindings'

export function programmeGraphEdge(id: string, fromPrId: string, toPrId: string, kind: ProgrammeDependency['kind']): ProgrammeDependency {
  return { id, programmeId: 'programme-1', fromPrId, toPrId, kind, evidence: null }
}

export function programmeGraph(): ProgrammeGraphSnapshot {
  return {
    nodes: [
      programmePr({ id: 'a', key: '#1', groupId: 'foundation', title: 'Foundation', status: 'merged', stackId: 'stack-1' }),
      programmePr({ id: 'b', key: '#2', groupId: 'foundation', title: 'Service', stackId: 'stack-1' }),
      programmePr({ id: 'c', key: '#3', groupId: 'delivery', title: 'Delivery', estimatedMinutes: null }),
      programmePr({ id: 'd', key: '#1', groupId: 'delivery', title: 'Context', repositoryId: 'repo-2' }),
      programmePr({ id: 'e', key: '#5', groupId: 'foundation', title: 'Independent sibling' }),
    ],
    lanes: [
      { id: 'foundation', programmeId: 'programme-1', label: 'Foundation', order: 0 },
      { id: 'delivery', programmeId: 'programme-1', label: 'Delivery', order: 1 },
    ],
    blockingEdges: [
      programmeGraphEdge('ab', 'a', 'b', 'stack'),
      programmeGraphEdge('bc', 'b', 'c', 'production'),
      programmeGraphEdge('ae', 'a', 'e', 'stack'),
    ],
    relatesEdges: [programmeGraphEdge('dc', 'd', 'c', 'relates')],
    criticalPath: { prIds: ['b', 'c'], edgeIds: ['bc'], minutes: 15, unknownMinutePrIds: ['c'] },
    blockingCycle: null,
  }
}
