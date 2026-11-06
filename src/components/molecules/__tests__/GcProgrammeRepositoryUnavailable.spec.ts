import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcProgrammeRepositoryUnavailable from '@/components/molecules/GcProgrammeRepositoryUnavailable.vue'
import {
  PROGRAMME_REPOSITORY_COPY, PROGRAMME_UNAVAILABLE_KINDS, programmeUnavailableKind,
} from '@/constants/programmeRepository'
import { useShellStore } from '@/stores/shell'
import type { ProgrammeRepositoryState } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const openRepositoryMock = vi.hoisted(() => vi.fn())
vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: openRepositoryMock, opening: ref(false) }) }),
}))

const CASES = [
  { state: { kind: 'notOpenedLocally' }, label: PROGRAMME_REPOSITORY_COPY.notOpenedLocally, action: 'clone', actionLabel: PROGRAMME_REPOSITORY_COPY.clone },
  { state: { kind: 'unavailable', reason: 'missing' }, label: PROGRAMME_REPOSITORY_COPY.missing, action: 'open', actionLabel: PROGRAMME_REPOSITORY_COPY.open },
  { state: { kind: 'unavailable', reason: 'invalidRepository' }, label: PROGRAMME_REPOSITORY_COPY.invalidRepository, action: 'open', actionLabel: PROGRAMME_REPOSITORY_COPY.open },
  { state: { kind: 'unavailable', reason: 'permissionDenied' }, label: PROGRAMME_REPOSITORY_COPY.permissionDenied, action: 'open', actionLabel: PROGRAMME_REPOSITORY_COPY.open },
] as const satisfies readonly { state: ProgrammeRepositoryState; label: string; action: 'open' | 'clone'; actionLabel: string }[]

function render(state: ProgrammeRepositoryState) {
  return mount(GcProgrammeRepositoryUnavailable, { props: { state }, global: { plugins: [createPinia()] } })
}

describe('GcProgrammeRepositoryUnavailable', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    openRepositoryMock.mockReset()
  })

  it('covers every unavailable kind', () => {
    expect(CASES.map(item => programmeUnavailableKind(item.state))).toEqual([...PROGRAMME_UNAVAILABLE_KINDS])
  })

  it.each(CASES)('shows the typed reason and the $action action for $label', ({ state, label, action, actionLabel }) => {
    const wrapper = render(state)
    expect(wrapper.get('[data-ui="programme.repository-unavailable"]').text()).toBe(label)
    const button = wrapper.get('[data-ui="programme.repository-action"]')
    expect(button.text()).toBe(actionLabel)
    expect(button.attributes('data-action')).toBe(action)
  })

  it('opens the repository picker for a path reason and requests the clone dialog otherwise', async () => {
    const shell = useShellStore()
    const open = render({ kind: 'unavailable', reason: 'missing' })
    await open.get('[data-ui="programme.repository-action"]').trigger('click')
    expect(openRepositoryMock).toHaveBeenCalledTimes(1)
    expect(shell.cloneRequestRevision).toBe(0)
    const clone = render({ kind: 'notOpenedLocally' })
    await clone.get('[data-ui="programme.repository-action"]').trigger('click')
    expect(openRepositoryMock).toHaveBeenCalledTimes(1)
    expect(shell.cloneRequestRevision).toBe(1)
  })

  it('renders nothing for an available repository', () => {
    expect(render({ kind: 'available' }).find('[data-ui="programme.repository-unavailable"]').exists()).toBe(false)
  })
})
