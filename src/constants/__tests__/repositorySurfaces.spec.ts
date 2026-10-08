import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_VIEW_TABS } from '@/constants/repositoryHeader'
import { REPOSITORY_SURFACES } from '@/constants/repositoryView'
import { RAIL_DESTINATIONS } from '@/constants/shell'

describe('repository surface icons (NGG-1678)', () => {
  it('gives every repository surface its own icon', () => {
    expect(REPOSITORY_VIEW_TABS.length).toBeGreaterThan(0)
    expect(REPOSITORY_SURFACES.length).toBeGreaterThan(REPOSITORY_VIEW_TABS.length)
    const names = REPOSITORY_SURFACES.map(surface => surface.icon)
    expect(names.length).toBeGreaterThan(REPOSITORY_VIEW_TABS.length)
    expect(new Set(names).size).toBe(names.length)
  })

  it('renders different markup for every surface icon', () => {
    const markup = REPOSITORY_SURFACES.map(surface => mount(GcIcon, { props: { name: surface.icon } }).html())
    expect(markup.length).toBeGreaterThan(REPOSITORY_VIEW_TABS.length)
    expect(new Set(markup).size).toBe(markup.length)
  })

  it('carries each switcher tab icon from its surface', () => {
    expect(REPOSITORY_VIEW_TABS.length).toBeGreaterThan(0)
    for (const tab of REPOSITORY_VIEW_TABS) {
      expect(tab.icon).toBe(REPOSITORY_SURFACES.find(surface => surface.id === tab.id)?.icon)
    }
  })

  it('labels navigation rail destinations in full words rather than abbreviations', () => {
    expect(RAIL_DESTINATIONS.length).toBeGreaterThan(0)
    const labels = RAIL_DESTINATIONS.map(destination => SHELL_COPY[destination.view])
    expect(new Set(labels).size).toBe(labels.length)
    for (const label of labels) expect(label.length).toBeGreaterThan('PRs'.length + 1)
    expect(SHELL_COPY.repository).not.toBe('Repo')
    expect(SHELL_COPY.pullRequests).not.toBe('PRs')
  })
})
