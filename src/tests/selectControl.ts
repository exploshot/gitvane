import type { VueWrapper } from '@vue/test-utils'
import { nextTick } from 'vue'

export const SELECT_TRIGGER_SELECTOR = '[role="combobox"]'
export const SELECT_POPUP_SELECTOR = '.gc-select-popup'

export function selectPopup(): HTMLElement | null {
  return document.body.querySelector<HTMLElement>(SELECT_POPUP_SELECTOR)
}

export function selectOptions(): HTMLElement[] {
  return [...document.body.querySelectorAll<HTMLElement>(`${SELECT_POPUP_SELECTOR} [role="option"]`)]
}

export async function chooseOption(wrapper: VueWrapper, value: string): Promise<void> {
  await wrapper.get(SELECT_TRIGGER_SELECTOR).trigger('click')
  await nextTick()
  const option = selectOptions().find(candidate => candidate.dataset.value === value)
  if (option === undefined) throw new Error(`no select option with value ${value}`)
  option.click()
  await nextTick()
}
