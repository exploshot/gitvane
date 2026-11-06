import { Fragment, Text } from 'vue'
import type { VNode, VNodeArrayChildren, VNodeNormalizedChildren } from 'vue'

import { SELECT_NO_INDEX } from '@/constants/select'

export type ListboxChoice = { value: string, label: string, disabled: boolean }

export type TypeaheadState = { query: string, at: number }

export function listboxOptionId(listboxId: string, index: number): string {
  return `${listboxId}-option-${index}`
}

export function firstEnabledIndex(choices: readonly ListboxChoice[]): number {
  return choices.findIndex(choice => !choice.disabled)
}

export function lastEnabledIndex(choices: readonly ListboxChoice[]): number {
  for (let index = choices.length - 1; index >= 0; index -= 1) {
    if (choices[index]?.disabled === false) return index
  }
  return SELECT_NO_INDEX
}

export function stepEnabledIndex(choices: readonly ListboxChoice[], from: number, direction: 1 | -1): number {
  if (from === SELECT_NO_INDEX) return direction === 1 ? firstEnabledIndex(choices) : lastEnabledIndex(choices)
  for (let index = from + direction; index >= 0 && index < choices.length; index += direction) {
    if (choices[index]?.disabled === false) return index
  }
  return from
}

export function advanceTypeahead(previous: TypeaheadState, key: string, now: number, resetMs: number): TypeaheadState {
  const query = now - previous.at > resetMs ? key : previous.query + key
  return { query, at: now }
}

export function typeaheadIndex(choices: readonly ListboxChoice[], from: number, query: string): number {
  const first = query[0]
  if (first === undefined) return SELECT_NO_INDEX
  const repeated = [...query].every(character => character === first)
  const needle = (repeated ? first : query).toLowerCase()
  const start = repeated || from === SELECT_NO_INDEX ? from + 1 : from
  for (let offset = 0; offset < choices.length; offset += 1) {
    const index = (start + offset) % choices.length
    const choice = choices[index]
    if (choice !== undefined && !choice.disabled && choice.label.toLowerCase().startsWith(needle)) return index
  }
  return SELECT_NO_INDEX
}

function textOf(children: VNodeNormalizedChildren): string {
  if (typeof children === 'string') return children
  if (!Array.isArray(children)) return ''
  return children.map(child => {
    if (typeof child === 'string') return child
    if (child !== null && typeof child === 'object' && 'type' in child && child.type === Text) return typeof child.children === 'string' ? child.children : ''
    return ''
  }).join('')
}

function isDisabled(value: unknown): boolean {
  return value !== undefined && value !== null && value !== false
}

function flatten(nodes: VNodeArrayChildren): VNode[] {
  const found: VNode[] = []
  for (const node of nodes) {
    if (Array.isArray(node)) found.push(...flatten(node))
    else if (node !== null && typeof node === 'object' && 'type' in node) {
      if (node.type === Fragment && Array.isArray(node.children)) found.push(...flatten(node.children))
      else if (node.type === 'option') found.push(node)
    }
  }
  return found
}

export function collectSlotChoices(nodes: VNodeArrayChildren): ListboxChoice[] {
  return flatten(nodes).map(node => {
    const label = textOf(node.children)
    const value = node.props?.value
    return { value: value === undefined || value === null ? label : String(value), label, disabled: isDisabled(node.props?.disabled) }
  })
}
