import type { StackImportPreview } from '@/types/generated/bindings'
import {
  graphiteImportPreviewFixture, linearStackFixture, NODE_A_SHA, stackEdge, stackNode, TRUNK_SHA,
} from '@/tests/support/stackFixtures'

export const GRAPHITE_CAPTURED_BRANCHES = {
  trunk: 'main',
  firstRoot: 'CI_add_report_generation',
  firstTip: 'dependencies_try_overrides',
  secondRoot: 'fix-ci-with-package-feed',
  longName: 'ABC-101-nested-report-hierarchy',
} as const

export function graphiteForkImportPreviewFixture(): StackImportPreview {
  const { trunk, firstRoot, firstTip, secondRoot } = GRAPHITE_CAPTURED_BRANCHES
  return graphiteImportPreviewFixture({
    stacks: [
      linearStackFixture({
        id: firstRoot,
        nodes: [stackNode(firstRoot, NODE_A_SHA), stackNode(firstTip, NODE_A_SHA)],
        edges: [stackEdge(firstRoot, trunk, TRUNK_SHA), stackEdge(firstTip, firstRoot, NODE_A_SHA)],
      }),
      linearStackFixture({
        id: secondRoot,
        nodes: [stackNode(secondRoot, NODE_A_SHA)],
        edges: [stackEdge(secondRoot, trunk, TRUNK_SHA)],
      }),
    ],
    unimportable: [],
    membershipChoices: [],
    bindingHints: [],
    frozenBranches: [],
  })
}

export function graphiteLongNameImportPreviewFixture(): StackImportPreview {
  const { trunk, longName } = GRAPHITE_CAPTURED_BRANCHES
  return graphiteImportPreviewFixture({
    stacks: [linearStackFixture({
      id: longName,
      nodes: [stackNode(longName, NODE_A_SHA)],
      edges: [stackEdge(longName, trunk, TRUNK_SHA)],
    })],
    unimportable: [],
    membershipChoices: [],
    bindingHints: [],
    frozenBranches: [],
  })
}
