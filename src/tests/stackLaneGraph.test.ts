import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { parse } from 'postcss'

import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import { diamondStackFixture, linearStackFixture, stackEdge, stackNode, TRUNK_SHA, NODE_A_SHA } from '@/tests/support/stackFixtures'
import { STACK_GRAPH, STACK_LANE_PALETTE } from '@/constants/stackGraph'

describe('GcStackLaneGraph', () => {
  it('marks only the rejected parent pair and preserves a node with a valid parent', () => {
    const fixture = diamondStackFixture()
    const stack = { ...fixture,
      nodes: ['a', 'e'].map((branchName) => ({ ...fixture.nodes[0]!, branchName })),
      edges: ['a', 'e'].map((childBranch) => ({ ...fixture.edges[0]!, childBranch, parentBranch: 'main' })),
    }
    const wrapper = mount(GcStackLaneGraph, { props: { stack, unimportableItems: [
      { branchName: 'a', parentBranch: 'e', reason: 'forkNotAncestor' },
      { branchName: 'excluded', parentBranch: 'main', reason: 'forkNotAncestor' },
    ] } })
    expect(wrapper.findAll('path')).toHaveLength(stack.edges.length + 2)
    expect(wrapper.get('[data-stack-edge-child="a"][data-stack-edge-parent="main"]').classes()).not.toContain('is-unimportable')
    expect(wrapper.get('[data-stack-edge-child="a"][data-stack-edge-parent="e"]').classes()).toContain('is-unimportable')
    expect(wrapper.findAll('circle')).toHaveLength(stack.nodes.length + 2)
    expect(wrapper.findAll('circle.is-unimportable')).toHaveLength(1)
  })

  it('exposes a treegrid with primary-parent levels, selection and one tab stop', () => {
    const stack = diamondStackFixture()
    const wrapper = mount(GcStackLaneGraph, { props: { stack, selectedBranch: 'feature/b' } })
    expect(wrapper.get('[role="treegrid"]').attributes('aria-label')).toBe('Branch tree')
    expect(wrapper.findAll('[role="row"][data-branch]')).toHaveLength(stack.nodes.length + 1)
    expect(wrapper.get('[data-branch="main"]').attributes('aria-level')).toBe('1')
    expect(wrapper.get('[data-branch="feature/a"]').attributes('aria-level')).toBe('2')
    expect(wrapper.get('[data-branch="feature/join"]').attributes('aria-level')).toBe('4')
    expect(wrapper.get('[data-branch="feature/b"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.findAll('[tabindex="0"]')).toHaveLength(1)
    expect(wrapper.get('[tabindex="0"]').attributes('data-branch')).toBe('feature/b')
    expect(wrapper.get('[data-branch="feature/d"]').attributes('aria-expanded')).toBeUndefined()
    expect(wrapper.findAll('[role="columnheader"]')).toHaveLength(3)
  })

  it('NGG-1721 uses a seven-column overview with palette links and one node per branch and trunk', () => {
    const stack = diamondStackFixture()
    const wrapper = mount(GcStackLaneGraph, { props: { stack, overview: true, selectedBranch: 'feature/b', currentBranch: 'feature/b', showStep: false, showLegend: false } })
    const headers = wrapper.findAll('[role="columnheader"]')
    const rows = wrapper.findAll('[data-branch]')
    const nodes = wrapper.findAll('svg.stack-lane-graph__lanes circle')
    const edges = wrapper.findAll('svg.stack-lane-graph__lanes path')
    expect(headers.length).toBeGreaterThan(0)
    expect(rows.length).toBeGreaterThan(0)
    expect(nodes.length).toBeGreaterThan(0)
    expect(edges.length).toBeGreaterThan(0)
    expect(headers.map((header) => header.text())).toEqual(['Graph', 'Branch', 'State', 'Pull request', 'Parent / base', 'Tip', '↑ / ↓'])
    expect(rows).toHaveLength(stack.nodes.length + 1)
    expect(nodes).toHaveLength(rows.length)
    expect(edges).toHaveLength(stack.edges.length)
    expect(edges[0]!.attributes('style')).toContain('--edge-color: var(--gc-palette-')
    expect(wrapper.get('[data-branch="feature/b"]').classes()).toContain('is-selected')
    expect(wrapper.findAll('svg.stack-lane-graph__lanes circle.is-current')).toHaveLength(1)
    expect(wrapper.get('[data-branch="main"]').classes()).toContain('is-trunk')
    expect(wrapper.get('[data-branch="main"]').findComponent(GcRefChip).props('tone')).toBe('trunk')
    expect(wrapper.find('.stack-lane-graph__legend').exists()).toBe(false)
    expect(wrapper.find('.stack-lane-graph__step').exists()).toBe(false)
  })

  it('NGG-1721 resolves every overview lane color in dark and light themes', () => {
    const stylesheet = parse(readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8'))
    const themes = [':root', ":root[data-gc-theme='light']"]
    expect(STACK_LANE_PALETTE.length).toBeGreaterThan(0)
    for (const theme of themes) {
      const declarations = new Map<string, string>()
      let matchingRules = 0
      stylesheet.walkRules(theme, (rule) => {
        matchingRules += 1
        rule.walkDecls((declaration) => { declarations.set(declaration.prop, declaration.value) })
      })
      expect(matchingRules).toBeGreaterThan(0)
      expect(declarations.size).toBeGreaterThan(0)
      for (const variable of STACK_LANE_PALETTE) {
        const name = variable.slice('var('.length, -1)
        expect(declarations.get(name)).toMatch(/^#[\da-f]{6}$/i)
      }
    }
  })

  it('NGG-1721 expands the overview graph column for a fifth lane', () => {
    const siblings = Array.from({ length: STACK_LANE_PALETTE.length + 1 }, (_, index) => `feature/${index}`)
    const stack = linearStackFixture({
      nodes: siblings.map((branchName) => stackNode(branchName, NODE_A_SHA)),
      edges: siblings.map((branchName) => stackEdge(branchName, 'main', TRUNK_SHA)),
    })
    const wrapper = mount(GcStackLaneGraph, { props: { stack, overview: true, showStep: false } })
    const svg = wrapper.get('svg')
    const circles = svg.findAll('circle')
    const xPositions = circles.map((circle) => Number(circle.attributes('cx')))
    const width = Number(svg.attributes('width'))
    expect(siblings.length).toBeGreaterThan(0)
    expect(circles.length).toBeGreaterThan(0)
    expect(Math.max(...xPositions)).toBeGreaterThan(STACK_GRAPH.overviewLaneWidth)
    expect(width).toBeGreaterThan(Math.max(...xPositions) + STACK_GRAPH.nodeRadius)
    expect(wrapper.get('[role="treegrid"]').attributes('style')).toContain(`--lane-width: ${width}px`)
  })

  it('moves focus in visual order and selects only on Enter or Space', async () => {
    const wrapper = mount(GcStackLaneGraph, { attachTo: document.body, props: { stack: diamondStackFixture() } })
    try {
      const row = (branch: string) => wrapper.get(`[data-branch="${branch}"]`)
      await row('feature/d').trigger('keydown', { key: 'ArrowDown' })
      expect(document.activeElement).toBe(row('feature/join').element)
      await row('feature/join').trigger('keydown', { key: 'ArrowUp' })
      expect(document.activeElement).toBe(row('feature/d').element)
      await row('feature/d').trigger('keydown', { key: 'End' })
      expect(document.activeElement).toBe(row('main').element)
      await row('main').trigger('keydown', { key: 'Home' })
      expect(document.activeElement).toBe(row('feature/d').element)
      expect(wrapper.emitted('select')).toBeUndefined()
      await row('feature/d').trigger('keydown', { key: 'Enter' })
      await row('feature/d').trigger('keydown', { key: ' ' })
      expect(wrapper.emitted('select')).toEqual([['feature/d'], ['feature/d']])
      expect(wrapper.findAll('[tabindex="0"]')).toHaveLength(1)
    } finally {
      wrapper.unmount()
    }
  })

  it('collapses and expands with arrows and navigates primary parents and children', async () => {
    const wrapper = mount(GcStackLaneGraph, { attachTo: document.body, props: { stack: diamondStackFixture() } })
    try {
      const row = (branch: string) => wrapper.get(`[data-branch="${branch}"]`)
      await row('feature/a').trigger('keydown', { key: 'ArrowLeft' })
      expect(row('feature/a').attributes('aria-expanded')).toBe('false')
      expect(wrapper.findAll('[data-branch]')).toHaveLength(2)
      await row('feature/a').trigger('keydown', { key: 'ArrowRight' })
      expect(row('feature/a').attributes('aria-expanded')).toBe('true')
      expect(wrapper.findAll('[data-branch]')).toHaveLength(6)
      await row('feature/a').trigger('keydown', { key: 'ArrowRight' })
      expect(document.activeElement).toBe(row('feature/b').element)
      await row('feature/d').trigger('keydown', { key: 'ArrowLeft' })
      expect(document.activeElement).toBe(row('feature/join').element)
    } finally {
      wrapper.unmount()
    }
  })

  it('leaves keys on interactive detail controls to their own handlers', async () => {
    const wrapper = mount(GcStackLaneGraph, {
      props: { stack: diamondStackFixture() },
      slots: { details: '<button data-detail-action>Choose membership</button>' },
    })
    await wrapper.get('[data-detail-action]').trigger('keydown', { key: ' ' })
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('reveals a hidden descendant selected by the branch walk', async () => {
    const stack = diamondStackFixture()
    const wrapper = mount(GcStackLaneGraph, { props: { stack, selectedBranch: 'feature/a' } })
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
    await wrapper.get('[data-branch="feature/a"] .stack-lane-graph__toggle').trigger('click')
    expect(wrapper.findAll('[data-branch]')).toHaveLength(2)
    expect(wrapper.emitted('select')).toEqual([['feature/a']])
    await wrapper.setProps({ selectedBranch: 'feature/d' })
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
    expect(wrapper.get('[data-branch="feature/d"] button').attributes('aria-pressed')).toBe('true')
  })

  it('resets collapsed branches when switching stacks', async () => {
    const stack = diamondStackFixture()
    const wrapper = mount(GcStackLaneGraph, { props: { stack } })
    await wrapper.get('[data-branch="feature/a"] .stack-lane-graph__toggle').trigger('click')
    expect(wrapper.findAll('[data-branch]')).toHaveLength(2)
    await wrapper.setProps({ stack: { ...stack, id: 'another-stack' } })
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
  })
})
