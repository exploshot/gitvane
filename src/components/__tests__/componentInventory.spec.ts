import { describe, expect, it } from 'vitest'

const deletedNames = [
  'GcWorkspaceRow',
  'GcCommitDiffLine',
  'GcSettingsDangerZone',
  'GcPullRequestRow',
  'GcSettingsRadioCard',
  'GcSettingsStepper',
  'GcAgentActivityItem',
  'GcSettingsSlider',
]

describe('component inventory', () => {
  it('excludes the removed components from the live component set', () => {
    const paths = [
      ...Object.keys(import.meta.glob('@/components/atoms/*.vue')),
      ...Object.keys(import.meta.glob('@/components/molecules/*.vue')),
    ]
    expect(paths.length).toBeGreaterThan(0)
    const removed = paths.filter(path => deletedNames.some(name => path.endsWith(`/${name}.vue`)))
    expect(removed).toHaveLength(0)
  })
})
