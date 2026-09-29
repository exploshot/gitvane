<script setup lang="ts">
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { COMPARE_VIEW_TAB, CONFLICTS_VIEW_TAB, REPOSITORY_HEADER_COPY as copy, REPOSITORY_VIEW_TABS } from '@/constants/repositoryHeader'
import type { RepositoryViewTab } from '@/constants/repositoryHeader'
import type { RepositorySurface } from '@/constants/repositoryView'

const props = withDefaults(defineProps<{
  surface: RepositorySurface
  conflicts?: boolean
  conflictCount?: number | null
  compare?: boolean
}>(), { conflicts: false, conflictCount: null, compare: false })
const emit = defineEmits<{ select: [surface: RepositorySurface] }>()

const contextual = computed<RepositoryViewTab[]>(() => [
  ...(props.conflicts ? [CONFLICTS_VIEW_TAB] : []),
  ...(props.compare ? [COMPARE_VIEW_TAB] : []),
])
const tabs = computed(() => [...REPOSITORY_VIEW_TABS, ...contextual.value])
const focusable = computed(() => tabs.value.some(tab => tab.id === props.surface) ? props.surface : REPOSITORY_VIEW_TABS[0]?.id)
const FOCUS_KEYS = ['ArrowRight', 'ArrowLeft', 'Home', 'End'] as const
const ACTIVATE_KEY = 'Enter'

function focusTarget(key: typeof FOCUS_KEYS[number], index: number, count: number): number {
  if (key === 'ArrowRight') return (index + 1) % count
  if (key === 'ArrowLeft') return (index - 1 + count) % count
  return key === 'Home' ? 0 : count - 1
}
function isFocusKey(key: string): key is typeof FOCUS_KEYS[number] {
  return (FOCUS_KEYS as readonly string[]).includes(key)
}
function onKeydown(event: KeyboardEvent): void {
  const list = event.currentTarget
  const target = event.target
  if (!(list instanceof HTMLElement) || !(target instanceof Element)) return
  const current = target.closest<HTMLButtonElement>('[role="tab"]')
  if (current === null) return
  if (event.key === ACTIVATE_KEY) {
    event.preventDefault()
    current.click()
    return
  }
  if (!isFocusKey(event.key)) return
  const buttons = Array.from(list.querySelectorAll<HTMLButtonElement>('[role="tab"]'))
  event.preventDefault()
  buttons[focusTarget(event.key, buttons.indexOf(current), buttons.length)]?.focus()
}
</script>

<template>
  <div role="tablist" :aria-label="copy.views" data-ui="repo.view-switcher" class="view-switcher" @keydown="onKeydown">
    <template v-for="tab in tabs" :key="tab.id">
      <span v-if="tab === contextual[0]" aria-hidden="true" class="view-divider" />
      <button type="button" role="tab" :data-repository-surface="tab.id" :aria-selected="tab.id === surface"
        :tabindex="tab.id === focusable ? 0 : -1" :title="tab.title" :class="{ conflict: tab.id === CONFLICTS_VIEW_TAB.id }"
        @click="emit('select', tab.id)">
        <GcIcon v-if="tab.id === CONFLICTS_VIEW_TAB.id" name="warning" size="tiny" />
        <span>{{ tab.label }}</span>
        <span v-if="tab.id === CONFLICTS_VIEW_TAB.id && conflictCount !== null" data-ui="repo.view-switcher.count" class="view-count">{{ conflictCount }}</span>
      </button>
    </template>
  </div>
</template>

<style scoped>
.view-switcher { display: flex; flex: none; align-items: stretch; gap: var(--gc-size-2); height: var(--gc-size-28); padding: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-bg); font-size: var(--gc-size-11); white-space: nowrap; }
.view-switcher button { display: inline-flex; align-items: center; gap: var(--gc-size-4); height: 100%; padding: 0 var(--gc-size-10); border-radius: var(--gc-size-4); color: var(--gc-tx2); }
.view-switcher button:hover { background: var(--gc-elev); color: var(--gc-tx); }
.view-switcher button[aria-selected=true] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.view-switcher button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.view-switcher button.conflict { color: var(--gc-amber); }
.view-divider { align-self: center; width: var(--gc-size-1); height: var(--gc-size-14); margin: 0 var(--gc-size-2); background: var(--gc-bd); }
.view-count { padding: 0 var(--gc-size-4); border-radius: var(--gc-size-3); background: var(--gc-elev2); font-weight: 600; }
</style>
