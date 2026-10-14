import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcGrantRevocationConfirmation from '@/components/molecules/GcGrantRevocationConfirmation.vue'

const TITLE = 'Revoke access to /repo?'
const BODY = 'Access will stop until the repository is authorized again.'
const CANCEL_LABEL = 'Cancel'
const CONFIRM_LABEL = 'Revoke access'
const UI = 'grant-revocation-confirmation'

function mountConfirmation(busy: boolean) {
  return mount(GcGrantRevocationConfirmation, {
    props: {
      title: TITLE,
      body: BODY,
      busy,
      cancelLabel: CANCEL_LABEL,
      confirmLabel: CONFIRM_LABEL,
      ui: UI,
    },
    global: { stubs: { teleport: true } },
  })
}

describe('GcGrantRevocationConfirmation', () => {
  it('shows the supplied copy and emits cancel and confirm', async () => {
    const wrapper = mountConfirmation(false)

    expect(wrapper.get('[role="alertdialog"]').text()).toContain(TITLE)
    expect(wrapper.get(`[data-ui="${UI}.body"]`).text()).toBe(BODY)
    await wrapper.get(`[data-ui="${UI}.cancel"]`).trigger('click')
    await wrapper.get(`[data-ui="${UI}.confirm"]`).trigger('click')
    expect(wrapper.emitted('cancel')).toHaveLength(1)
    expect(wrapper.emitted('confirm')).toHaveLength(1)
  })

  it('disables both actions and ignores modal dismissal while busy', async () => {
    const wrapper = mountConfirmation(true)

    await wrapper.get(`[data-ui="${UI}.cancel"]`).trigger('click')
    await wrapper.get(`[data-ui="${UI}.confirm"]`).trigger('click')
    await wrapper.get('[data-modal-close]').trigger('click')
    expect(wrapper.get(`[data-ui="${UI}.cancel"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.get(`[data-ui="${UI}.confirm"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.emitted('cancel')).toBeUndefined()
    expect(wrapper.emitted('confirm')).toBeUndefined()
  })
})
