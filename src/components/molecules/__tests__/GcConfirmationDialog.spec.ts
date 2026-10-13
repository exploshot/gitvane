import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcButton from '@/components/atoms/GcButton.vue'
import GcConfirmationDialog from '@/components/molecules/GcConfirmationDialog.vue'

const BODY = 'Access will stop until the repository is authorized again.'
const CANCEL_LABEL = 'Cancel'
const CONFIRM_LABEL = 'Revoke access'
const UI = 'grant-revocation-confirmation'

function mountConfirmation(busy: boolean) {
  return mount(GcConfirmationDialog, {
    props: {
      body: BODY,
      busy,
      cancelLabel: CANCEL_LABEL,
      confirmLabel: CONFIRM_LABEL,
      ui: UI,
    },
  })
}

describe('GcConfirmationDialog', () => {
  it('shows the question above default-size actions and emits cancel and confirm', async () => {
    const wrapper = mountConfirmation(false)

    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(wrapper.get(`[data-ui="${UI}.body"]`).text()).toBe(BODY)
    expect(wrapper.element.firstElementChild?.tagName).toBe('P')
    expect(wrapper.findAllComponents(GcButton).map(button => button.props('size'))).toEqual(['default', 'default'])
    await wrapper.get(`[data-ui="${UI}.cancel"]`).trigger('click')
    await wrapper.get(`[data-ui="${UI}.confirm"]`).trigger('click')
    expect(wrapper.emitted('cancel')).toHaveLength(1)
    expect(wrapper.emitted('confirm')).toHaveLength(1)
  })

  it('disables confirm but keeps cancel available while busy', async () => {
    const wrapper = mountConfirmation(true)

    await wrapper.get(`[data-ui="${UI}.cancel"]`).trigger('click')
    await wrapper.get(`[data-ui="${UI}.confirm"]`).trigger('click')
    expect(wrapper.get(`[data-ui="${UI}.cancel"]`).attributes('disabled')).toBeUndefined()
    expect(wrapper.get(`[data-ui="${UI}.confirm"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.emitted('cancel')).toHaveLength(1)
    expect(wrapper.emitted('confirm')).toBeUndefined()
  })

  it('disables cancel only when explicitly requested', async () => {
    const wrapper = mount(GcConfirmationDialog, {
      props: {
        busy: false,
        cancelLabel: CANCEL_LABEL,
        confirmLabel: CONFIRM_LABEL,
        ui: UI,
        cancelDisabled: true,
      },
    })

    await wrapper.get(`[data-ui="${UI}.cancel"]`).trigger('click')
    expect(wrapper.get(`[data-ui="${UI}.cancel"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.emitted('cancel')).toBeUndefined()
  })
})
