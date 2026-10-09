<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { useGlobalSearch } from '@/composables/useGlobalSearch'
import { SHELL_COPY } from '@/constants/copy'
import { GLOBAL_SEARCH_COPY } from '@/constants/globalSearch'
import { matchesKeyboardShortcut, OPEN_GLOBAL_SEARCH_SHORTCUT } from '@/constants/keyboardShortcuts'

const open = ref(false)
const listboxId = `global-search-listbox-${useId()}`
const {
  query, activeIndex, sections, flatResults, activeResult, reset, moveActive, activateCurrent,
} = useGlobalSearch()

const hasResults = computed(() => flatResults.value.length > 0)
const activeOptionId = computed(() => (activeResult.value === undefined || activeResult.value === null ? undefined : optionId(indexOf(activeResult.value.id))))

function optionId(index: number): string { return `${listboxId}-option-${index}` }
function indexOf(id: string): number { return flatResults.value.findIndex((entry) => entry.id === id) }

function show(): void { open.value = true }
function close(): void { open.value = false }

function onGlobalKeydown(event: KeyboardEvent): void {
  if (!matchesKeyboardShortcut(event, OPEN_GLOBAL_SEARCH_SHORTCUT, true)) return
  event.preventDefault()
  show()
}

function onListKeydown(event: KeyboardEvent): void {
  if (event.key === 'ArrowDown') { event.preventDefault(); moveActive(1); return }
  if (event.key === 'ArrowUp') { event.preventDefault(); moveActive(-1); return }
  if (event.key !== 'Enter') return
  event.preventDefault()
  if (activateCurrent()) close()
}

function activate(id: string): void {
  const target = flatResults.value.find((result) => result.id === id)
  if (target === undefined) return
  target.activate()
  close()
}

watch(open, (value) => { if (!value) reset() })

onMounted(() => document.addEventListener('keydown', onGlobalKeydown))
onBeforeUnmount(() => document.removeEventListener('keydown', onGlobalKeydown))

defineExpose({ show, close })
</script>

<template>
  <div data-ui="global-search">
    <button
      type="button" data-ui="global-search.trigger"
      :aria-label="GLOBAL_SEARCH_COPY.title" :title="SHELL_COPY.search"
      class="flex h-gc-32 w-gc-32 items-center justify-center gap-gc-8 rounded-gc-7 border border-bd bg-panel text-tx2 hover:bg-elev focus-visible:outline focus-visible:outline-ac xl:w-gc-260 xl:justify-start xl:px-gc-10"
      @click="show"
    >
      <GcIcon name="search" size="control" />
      <span class="hidden min-w-0 truncate text-gc-12_5 xl:inline">{{ SHELL_COPY.search }}</span>
      <kbd aria-hidden="true" class="ml-auto hidden shrink-0 font-mono text-gc-11 xl:inline">{{ SHELL_COPY.shortcut }}</kbd>
    </button>
    <GcModal :open="open" :title="GLOBAL_SEARCH_COPY.title" @close="close">
      <div data-ui="global-search.body" class="flex w-gc-420 flex-col gap-gc-8">
        <input
          v-model="query" type="text" role="combobox" data-ui="global-search.input" autofocus
          aria-autocomplete="list" autocomplete="off" :aria-expanded="hasResults"
          :aria-controls="hasResults ? listboxId : undefined" :aria-activedescendant="activeOptionId"
          :aria-label="GLOBAL_SEARCH_COPY.title" :placeholder="SHELL_COPY.search"
          class="rounded-gc-6 border border-bd bg-elev px-gc-9 py-gc-8 text-gc-13 text-tx focus-visible:outline-ac"
          @keydown="onListKeydown"
        >
        <p v-if="!hasResults" data-ui="global-search.empty" class="px-gc-4 py-gc-8 text-gc-12 text-tx2">
          {{ GLOBAL_SEARCH_COPY.noMatches }}
        </p>
        <div v-if="hasResults" :id="listboxId" role="listbox" :aria-label="GLOBAL_SEARCH_COPY.title" data-ui="global-search.listbox">
          <div v-for="section in sections" :key="section.id" role="group" :aria-label="section.label" data-ui="global-search.section" :data-section="section.id">
            <h3 aria-hidden="true" class="px-gc-4 py-gc-4 text-gc-11 font-semibold uppercase text-tx3">{{ section.label }}</h3>
            <div
              v-for="result in section.results" :id="optionId(indexOf(result.id))" :key="result.id" role="option" data-ui="global-search.result"
              :data-active="activeResult?.id === result.id" :aria-selected="activeResult?.id === result.id"
              class="flex w-full cursor-pointer flex-col items-start gap-gc-2 rounded-gc-6 px-gc-9 py-gc-6 text-left hover:bg-elev aria-selected:bg-elev"
              @mousedown.prevent @click="activate(result.id)"
              @mouseenter="activeIndex = indexOf(result.id)"
            >
              <span class="text-gc-13 text-tx">{{ result.label }}</span>
              <small class="text-gc-11 text-tx3">{{ result.detail }}</small>
            </div>
          </div>
        </div>
      </div>
    </GcModal>
  </div>
</template>
