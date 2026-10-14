import type { NodeCanvasGraph } from '@/types/nodeCanvas'

export function builtInFlowGraph(): NodeCanvasGraph {
  const nodes = [
    ['package', 'package.received', 40, 80, ['received']],
    ['plan', 'agents.plan', 290, 80, ['completed']],
    ['implement', 'agents.run', 540, 80, ['completed', 'failed']],
    ['review', 'agents.review', 790, 80, ['accepted', 'changes_needed']],
    ['repair', 'control.retry', 540, 300, ['retry', 'exhausted']],
    ['attention', 'control.attention', 1040, 300, []],
    ['harvest', 'delivery.harvest', 790, 530, ['completed']],
    ['integrate', 'delivery.integrate', 1040, 530, ['passed', 'failed']],
    ['cleanup', 'delivery.cleanup', 1290, 530, []],
  ] as const
  const connections = [
    ['package', 'received', 'plan'], ['plan', 'completed', 'implement'],
    ['implement', 'completed', 'review'], ['implement', 'failed', 'repair'],
    ['review', 'accepted', 'harvest'], ['review', 'changes_needed', 'repair'],
    ['repair', 'retry', 'implement'], ['repair', 'exhausted', 'attention'],
    ['harvest', 'completed', 'integrate'], ['integrate', 'passed', 'cleanup'],
    ['integrate', 'failed', 'repair'],
  ] as const
  return {
    nodes: nodes.map(([id, subtitle, x, y, outcomes]) => ({
      id, label: id, subtitle, icon: '', x, y, state: 'idle' as const, input: true,
      outputs: outcomes.map(outcome => ({ id: outcome, label: outcome })), problems: [],
    })),
    edges: connections.map(([from, port, to]) => ({
      id: `${from}:${port}`, from, port, to, label: port, taken: false,
    })),
  }
}
