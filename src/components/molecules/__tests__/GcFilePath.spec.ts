import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcFilePath from '@/components/molecules/GcFilePath.vue'

describe('GcFilePath', () => {
  it('distinguishes equal basenames while retaining the complete accessible paths', () => {
    const paths = ['src/components/item.vue', 'src/views/item.vue']
    const rows = paths.map(path => mount(GcFilePath, { props: { path } }))
    expect(rows).toHaveLength(2)
    expect(rows.map(row => row.get('[data-file-basename]').text())).toEqual(['item.vue', 'item.vue'])
    expect(rows.map(row => row.get('[data-file-directory]').text())).toEqual(['src/components/', 'src/views/'])
    expect(rows.map(row => row.get('.sr-only').text())).toEqual(paths)
    expect(rows.map(row => row.attributes('title'))).toEqual(paths)
  })

  it('omits a directory for root files and preserves an explicit rename description', async () => {
    const wrapper = mount(GcFilePath, { props: { path: 'README.md' } })
    expect(wrapper.get('[data-file-basename]').text()).toBe('README.md')
    expect(wrapper.find('[data-file-directory]').exists()).toBe(false)
    const label = 'docs/old.md → README.md'
    await wrapper.setProps({ label })
    expect(wrapper.attributes('title')).toBe(label)
    expect(wrapper.get('.sr-only').text()).toBe(label)
    expect(wrapper.get('[data-file-basename]').attributes('aria-hidden')).toBe('true')
  })
})
