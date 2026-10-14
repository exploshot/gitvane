import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackCandidateRow from '@/components/molecules/GcStackCandidateRow.vue'
import { STACK_COPY } from '@/constants/stacks'

describe('GcStackCandidateRow', () => {
  it('truncates a long branch chain on one line and keeps the full chain in the tooltip', () => {
    const branches = [
      'pki-16-spec-and-combination-tests-with-additional-coverage',
      'pki-16-follow-up-branch-for-expanded-configuration-coverage',
    ]
    const fullTitle = STACK_COPY.discoveryCandidateTitle(['main', ...branches])
    const wrapper = mount(GcStackCandidateRow, {
      props: {
        id: 'candidate-1',
        trunkBranch: 'main',
        branches,
        overlappingStackIds: [],
        busy: false,
      },
    })
    const rows = wrapper.findAll('[data-stack-candidate]')

    expect(rows.length).toBeGreaterThan(0)
    const row = wrapper.get('[data-stack-candidate]')
    expect(row.attributes('title')).toBe(fullTitle)

    const chain = row.get('.truncate.whitespace-nowrap')
    expect(chain.classes()).toContain('overflow-hidden')
    expect(chain.classes()).not.toContain('overflow-x-auto')

    const chips = chain.findAll('.font-mono')
    expect(chips.length).toBeGreaterThan(1)
    expect(chips.map((chip) => chip.get('[title]').attributes('title'))).toEqual(['main', ...branches])
  })
})
