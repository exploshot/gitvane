import { mount } from '@vue/test-utils'
import { defineComponent, ref } from 'vue'
import { describe, expect, it } from 'vitest'

import GcKeyCap from '@/components/atoms/GcKeyCap.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'

const StoreBackedHost = defineComponent({
  components: { GcPrCommentComposer },
  template: '<GcPrCommentComposer inline :initial-body="body" @update:body="body = $event" />',
  setup() {
    return { body: ref('') }
  },
})

describe('GcPrCommentComposer', () => {
  it('names the anchored line and file above an inline composer and offers the discard shortcut', () => {
    const wrapper = mount(GcPrCommentComposer, { props: { inline: true, contextLabel: 'Line 42', contextPath: 'src/a.ts' } })
    const header = wrapper.get('.rv-composer-inline-header')
    expect(header.text()).toContain(REVIEW_DRAFT_COPY.addComment)
    expect(header.text()).toContain('Line 42')
    expect(wrapper.get('.rv-composer-inline-path').text()).toBe('src/a.ts')
    expect(wrapper.get('.rv-composer-inline-path').attributes('title')).toBe('src/a.ts')
    const keycap = wrapper.findComponent(GcKeyCap)
    expect(keycap.props('token')).toBe(REVIEW_DRAFT_COPY.escapeKey)
    expect(wrapper.get('.rv-composer-inline-hint').text()).toContain(REVIEW_DRAFT_COPY.escapeHint)
  })

  it('omits the file line and the tab strip that only the standalone composer carries', () => {
    const inline = mount(GcPrCommentComposer, { props: { inline: true } })
    expect(inline.find('.rv-composer-inline-path').exists()).toBe(false)
    expect(inline.find('.rv-composer-tabs').exists()).toBe(false)
    const standalone = mount(GcPrCommentComposer)
    expect(standalone.find('.rv-composer-inline-header').exists()).toBe(false)
    expect(standalone.findAll('.rv-composer-tabs button')).toHaveLength(2)
  })

  it('selects and focuses the preview and write tabs with arrow keys', async () => {
    const wrapper = mount(GcPrCommentComposer, { attachTo: document.body })
    const tabs = wrapper.findAll<HTMLElement>('.rv-composer-tabs [role="tab"]')
    expect(tabs).toHaveLength(2)
    expect(tabs.map((tab) => tab.attributes('tabindex'))).toEqual(['0', '-1'])
    tabs[0]!.element.focus()

    await tabs[0]!.trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(tabs[1]!.element)
    expect(tabs[1]!.attributes('aria-selected')).toBe('true')
    expect(tabs.map((tab) => tab.attributes('tabindex'))).toEqual(['-1', '0'])
    expect(wrapper.find('.rv-composer-preview').exists()).toBe(true)
    expect(wrapper.get('.rv-composer-preview').classes()).toContain('gc-empty-state--inline')

    await tabs[1]!.trigger('keydown', { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(tabs[0]!.element)
    expect(tabs[0]!.attributes('aria-selected')).toBe('true')
    expect(wrapper.find('.rv-composer-input').exists()).toBe(true)
    wrapper.unmount()
  })

  it('confirms before discarding an edited body and cancels outright when nothing was typed', async () => {
    const untouched = mount(GcPrCommentComposer, { props: { inline: true } })
    await untouched.get('.rv-composer').trigger('keydown', { key: 'Escape' })
    expect(untouched.emitted('cancel')).toHaveLength(1)

    const edited = mount(GcPrCommentComposer, { props: { inline: true } })
    await edited.get('.rv-composer-input').setValue('a finding')
    await edited.get('.rv-composer').trigger('keydown', { key: 'Escape' })
    expect(edited.emitted('cancel')).toBeUndefined()
    const confirm = edited.get('[role="alertdialog"]')
    expect(confirm.attributes('aria-label')).toBe(REVIEW_DRAFT_COPY.discardTitle)
    const actions = confirm.findAll('.gc-modal-actions button')
    expect(actions).toHaveLength(2)
    await actions[1]?.trigger('click')
    expect(edited.emitted('cancel')).toHaveLength(1)
  })

  it('still confirms discard when a store-backed parent echoes typed text back through initialBody', async () => {
    const wrapper = mount(StoreBackedHost)
    await wrapper.get('.rv-composer-input').setValue('a finding')
    await wrapper.get('.rv-composer').trigger('keydown', { key: 'Escape' })
    const composer = wrapper.findComponent(GcPrCommentComposer)
    expect(composer.emitted('cancel')).toBeUndefined()
    const confirm = wrapper.get('[role="alertdialog"]')
    expect(confirm.attributes('aria-label')).toBe(REVIEW_DRAFT_COPY.discardTitle)
    await confirm.findAll('.gc-modal-actions button')[0]!.trigger('click')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect((wrapper.get('.rv-composer-input').element as HTMLTextAreaElement).value).toBe('a finding')
  })
})
