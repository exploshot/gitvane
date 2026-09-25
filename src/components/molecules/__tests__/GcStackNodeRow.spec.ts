import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import { STACK_JOIN_GATE_LABELS, STACK_JOIN_GATE_TONES } from '@/constants/stacks'
import type { StackJoinGate } from '@/constants/stacks'
import type { StackNavigationJoin } from '@/types/generated/bindings'

const BRANCH_NAME = 'feature/join'
const SECONDARY_PARENT = 'feature/c'
const SECOND_SECONDARY_PARENT = 'feature/d'
const MINIMUM_DISTINGUISHABLE_GATES = 2
const JOIN_PILL = `[data-stack-join-branch="${BRANCH_NAME}"]`

function isJoinGate(value: string): value is StackJoinGate {
  return value in STACK_JOIN_GATE_TONES
}

function declaredGates(): StackJoinGate[] {
  return Object.keys(STACK_JOIN_GATE_LABELS).filter(isJoinGate)
}

function joinWithParents(gateOpen: boolean, branchNames: readonly string[]): StackNavigationJoin {
  return {
    secondaryParents: branchNames.map((branchName) => ({ branchName, changeRequestNumber: null })),
    gateOpen,
  }
}

function mountRow(join: StackNavigationJoin | null) {
  return mount(GcStackNodeRow, { props: { branchName: BRANCH_NAME, verdict: 'unchanged', join } })
}

function renderedGate(join: StackNavigationJoin) {
  const pill = mountRow(join).get(JOIN_PILL)
  return {
    gate: pill.attributes('data-stack-join-gate'),
    label: pill.text(),
    title: pill.attributes('title'),
    classes: pill.attributes('class'),
  }
}

describe('GcStackNodeRow join gate', () => {
  it('shows provenance only with a structural resolution tier', () => {
    const detail = { engineVersion: 1, provenance: 'humanApproved' as const }
    const structural = mount(GcStackNodeRow, {
      props: { branchName: BRANCH_NAME, verdict: 'unchanged', resolutionTier: 'structural', resolutionDetail: detail },
    })
    expect(structural.get(`[data-stack-resolution-provenance="${BRANCH_NAME}"]`).attributes('data-stack-resolution-provenance-kind')).toBe(detail.provenance)
    const unrelated = mount(GcStackNodeRow, {
      props: { branchName: BRANCH_NAME, verdict: 'unchanged', resolutionTier: 'cherryPick', resolutionDetail: detail },
    })
    expect(unrelated.find(`[data-stack-resolution-provenance="${BRANCH_NAME}"]`).exists()).toBe(false)
  })

  it('labels a frozen branch', () => {
    const row = mount(GcStackNodeRow, { props: { branchName: BRANCH_NAME, verdict: 'unchanged', frozen: true } })
    expect(row.get(`[data-stack-frozen="${BRANCH_NAME}"]`).text()).toBe('Frozen')
  })
  it('renders a blocked join distinguishably from an open one', () => {
    const gates = declaredGates()
    expect(gates.length).toBeGreaterThanOrEqual(MINIMUM_DISTINGUISHABLE_GATES)

    const rendered = gates.map((gate) => ({
      expected: gate,
      ...renderedGate(joinWithParents(gate === 'open', [SECONDARY_PARENT])),
    }))
    expect(rendered).toHaveLength(gates.length)

    for (const entry of rendered) {
      expect(entry.gate).toBe(entry.expected)
      expect(entry.label).toBe(STACK_JOIN_GATE_LABELS[entry.expected])
    }
    expect(new Set(rendered.map((entry) => entry.gate)).size).toBe(gates.length)
    expect(new Set(rendered.map((entry) => entry.label)).size).toBe(gates.length)
    expect(new Set(rendered.map((entry) => entry.title)).size).toBe(gates.length)
    expect(new Set(rendered.map((entry) => entry.classes)).size).toBe(gates.length)
  })

  it('names every unlanded secondary parent in the blocked explanation', () => {
    const parents = [SECONDARY_PARENT, SECOND_SECONDARY_PARENT]
    const title = renderedGate(joinWithParents(false, parents)).title ?? ''
    expect(parents.length).toBeGreaterThan(1)
    for (const parent of parents) expect(title).toContain(parent)
  })

  it('renders no join gate on a node that has no join', () => {
    expect(mountRow(null).find(JOIN_PILL).exists()).toBe(false)
  })
})
