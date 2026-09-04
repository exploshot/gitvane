import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import RepositoryLoader from '@/components/RepositoryLoader.vue'
import { REPOSITORY_COPY } from '@/constants/copy'

enableAutoUnmount(afterEach)

const REPOSITORY_PATH = '/repositories/ngg'
const WHITESPACE_PATH = ' \t\n '

describe('RepositoryLoader', () => {
  it('uses repository copy for the input label and placeholder', () => {
    const wrapper = mount(RepositoryLoader)
    const input = wrapper.get('input')

    expect(input.attributes('aria-label')).toBe(REPOSITORY_COPY.loaderAriaLabel)
    expect(input.attributes('placeholder')).toBe(REPOSITORY_COPY.loaderPlaceholder)
  })

  it('emits the trimmed repository path on form submission', async () => {
    const wrapper = mount(RepositoryLoader)
    await wrapper.get('input').setValue(`  ${REPOSITORY_PATH}  `)
    await wrapper.get('form').trigger('submit')

    const submissions = wrapper.emitted('submit')
    expect(submissions).toBeDefined()
    expect(submissions?.length).toBeGreaterThan(0)
    expect(submissions).toEqual([[REPOSITORY_PATH]])
  })

  it('does not emit a submission for an empty path', async () => {
    const wrapper = mount(RepositoryLoader)
    const input = wrapper.get('input')
    await input.setValue(REPOSITORY_PATH)
    await input.setValue('')
    await wrapper.get('form').trigger('submit')

    expect(input.element.value).toBe('')
    expect(wrapper.emitted('submit')).toBeUndefined()
  })

  it('does not emit a submission for a whitespace-only path', async () => {
    const wrapper = mount(RepositoryLoader)
    const input = wrapper.get('input')
    await input.setValue(WHITESPACE_PATH)
    await wrapper.get('form').trigger('submit')

    expect(input.element.value.length).toBeGreaterThan(0)
    expect(input.element.value.trim()).toBe('')
    expect(wrapper.emitted('submit')).toBeUndefined()
  })
})
