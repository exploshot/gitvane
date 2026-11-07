import { multiplanPr } from '@/tests/support/multiplanFixtures'
import type { MultiplanDependency, MultiplanGraphSnapshot } from '@/types/generated/bindings'

export function multiplanGraphEdge(id: string, fromPrId: string, toPrId: string, kind: MultiplanDependency['kind']): MultiplanDependency {
  return { id, multiplanId: 'multiplan-1', fromPrId, toPrId, kind, evidence: null }
}

export function multiplanGraph(): MultiplanGraphSnapshot {
  return {
    nodes: [
      multiplanPr({ id: 'a', key: '#1', groupId: 'foundation', title: 'Foundation', status: 'merged', stackId: 'stack-1' }),
      multiplanPr({ id: 'b', key: '#2', groupId: 'foundation', title: 'Service', stackId: 'stack-1' }),
      multiplanPr({ id: 'c', key: '#3', groupId: 'delivery', title: 'Delivery', estimatedMinutes: null }),
      multiplanPr({ id: 'd', key: '#1', groupId: 'delivery', title: 'Context', repositoryId: 'repo-2' }),
      multiplanPr({ id: 'e', key: '#5', groupId: 'foundation', title: 'Independent sibling' }),
    ],
    lanes: [
      { id: 'foundation', multiplanId: 'multiplan-1', label: 'Foundation', order: 0 },
      { id: 'delivery', multiplanId: 'multiplan-1', label: 'Delivery', order: 1 },
    ],
    blockingEdges: [
      multiplanGraphEdge('ab', 'a', 'b', 'stack'),
      multiplanGraphEdge('bc', 'b', 'c', 'production'),
      multiplanGraphEdge('ae', 'a', 'e', 'stack'),
    ],
    relatesEdges: [multiplanGraphEdge('dc', 'd', 'c', 'relates')],
    criticalPath: { prIds: ['b', 'c'], edgeIds: ['bc'], minutes: 15, unknownMinutePrIds: ['c'] },
    blockingCycle: null,
  }
}
