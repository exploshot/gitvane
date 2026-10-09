import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import App from '../../../../src-tauri/tests/fixtures/preview/vue-vite/src/App.vue'

describe('Vue preview fixture application', () => {
  it('retains application state while repeated fragment and teleport instances mount and unmount', async () => {
    const portal = document.createElement('div')
    portal.id = 'portal'
    document.body.append(portal)
    const host = document.createElement('div')
    document.body.append(host)
    const wrapper = mount(App, { attachTo: host })
    const buttons = wrapper.findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    expect(wrapper.findAll('article').length).toBe(2)
    expect(portal.querySelectorAll('span').length).toBe(2)
    await wrapper.get('button:nth-of-type(1)').trigger('click')
    expect(wrapper.text()).toContain('Count 1')
    await wrapper.get('button:nth-of-type(2)').trigger('click')
    expect(wrapper.findAll('article')).toHaveLength(0)
    expect(portal.querySelectorAll('span')).toHaveLength(0)
    expect(wrapper.text()).toContain('Count 1')
    await wrapper.get('button:nth-of-type(2)').trigger('click')
    expect(wrapper.findAll('article').length).toBe(2)
    expect(wrapper.text()).toContain('Count 1')
    wrapper.unmount()
    host.remove()
    portal.remove()
  })
})
