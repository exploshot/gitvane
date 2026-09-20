import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcInboxScoreChip from '@/components/molecules/GcInboxScoreChip.vue'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_INBOX_SIGNAL_COPY,
  REVIEW_SCORE_BAR_MAXIMUM_PERCENT,
  REVIEW_SCORE_COPY,
  reviewScoreBarPercent,
  reviewScoreText,
} from '@/constants/reviewAnalysis'
import type { InboxRankingSignal, InboxScoreComponent } from '@/types/generated/bindings'

const signals = Object.keys(REVIEW_INBOX_SIGNAL_COPY) as InboxRankingSignal[]

function components(): InboxScoreComponent[] {
  return signals.map((signal, index) => ({
    signal,
    value: index === 0 ? { kind: 'unavailable' } : { kind: 'available', rawValue: index },
    weight: index + 1,
    contribution: index * 2,
  }))
}

describe('GcInboxScoreChip', () => {
  it('renders the rounded score and one breakdown row per signal', () => {
    const breakdown = components()
    expect(signals.length).toBeGreaterThanOrEqual(7)
    expect(breakdown).toHaveLength(signals.length)

    const wrapper = mount(GcInboxScoreChip, { props: { score: 12, components: breakdown } })

    expect(wrapper.get('.score-chip-value').text()).toBe(reviewScoreText(12))
    expect(wrapper.get('.score-popover-title').text()).toBe(REVIEW_SCORE_COPY.breakdown)
    const rendered = wrapper.findAll('.score-popover-row')
    expect(rendered).toHaveLength(breakdown.length)
    expect(rendered.map((row) => row.text().trim())).toEqual(breakdown.map((component) => REVIEW_SCORE_COPY.signalRow(
      REVIEW_INBOX_SIGNAL_COPY[component.signal],
      component.value.kind === 'available' ? reviewScoreText(component.value.rawValue) : REVIEW_SCORE_COPY.unavailableValue,
      reviewScoreText(component.weight),
      reviewScoreText(component.contribution),
    )))
    expect(wrapper.attributes('title')).toContain(`${REVIEW_SCORE_COPY.label} ${reviewScoreText(12)}`)
  })

  it('scales every bar against the largest contribution', () => {
    const breakdown = components()
    const largest = Math.max(...breakdown.map((component) => Math.abs(component.contribution)))
    expect(largest).toBeGreaterThan(0)

    const wrapper = mount(GcInboxScoreChip, { props: { score: 12, components: breakdown } })

    const fills = wrapper.findAll('.score-popover-fill')
    expect(fills).toHaveLength(breakdown.length)
    const widths = fills.map((fill) => Number.parseFloat((fill.element as HTMLElement).style.width))
    breakdown.forEach((component, index) => {
      expect(widths[index]).toBeCloseTo(reviewScoreBarPercent(component.contribution, largest), 5)
    })
    expect(Math.max(...widths)).toBeCloseTo(REVIEW_SCORE_BAR_MAXIMUM_PERCENT, 5)
  })

  it('marks an unavailable signal with the placeholder value and names the reason', () => {
    const breakdown = components()
    const unavailable = breakdown.filter((component) => component.value.kind === 'unavailable')
    expect(unavailable.length).toBeGreaterThan(0)

    const wrapper = mount(GcInboxScoreChip, { props: { score: 12, components: breakdown } })

    const dimmed = wrapper.findAll('.score-popover-row--unavailable')
    expect(dimmed).toHaveLength(unavailable.length)
    for (const row of dimmed) {
      expect(row.text()).toContain(REVIEW_SCORE_COPY.unavailableValue)
      expect(row.attributes('title')).toBe(REVIEW_ANALYSIS_COPY.rankingUnavailable)
    }
  })

  it('renders no breakdown when the ranking carried no components', () => {
    const wrapper = mount(GcInboxScoreChip, { props: { score: 0, components: [] } })
    expect(wrapper.find('.score-popover').exists()).toBe(false)
    expect(wrapper.get('.score-chip-value').text()).toBe(reviewScoreText(0))
  })
})
