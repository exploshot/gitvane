<script setup lang="ts">
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { useGlobalSearch } from '@/composables/useGlobalSearch'
import { isMacOsPlatform } from '@/composables/usePlatform'
import { SHELL_COPY } from '@/constants/copy'
import { GLOBAL_SEARCH_COMMAND_PREFIX, GLOBAL_SEARCH_COPY } from '@/constants/globalSearch'
import { keyboardShortcutChord, matchesKeyboardShortcut, OPEN_COMMAND_PALETTE_SHORTCUT, OPEN_GLOBAL_SEARCH_SHORTCUT } from '@/constants/keyboardShortcuts'

const open = ref(false)
const listboxId = `global-search-listbox-${useId()}`
const {
  query, commandMode, activeIndex, sections, flatResults, activeResult, reset, moveActive, activateCurrent,
} = useGlobalSearch()

const hasResults = computed(() => flatResults.value.length > 0)
const activeOptionId = computed(() => (activeResult.value === undefined || activeResult.value === null ? undefined : optionId(indexOf(activeResult.value.id))))

function optionId(index: number): string { return `${listboxId}-option-${index}` }
function indexOf(id: string): number { return flatResults.value.findIndex((entry) => entry.id === id) }

function show(): void { query.value = ''; open.value = true }
function showCommands(): void { query.value = GLOBAL_SEARCH_COMMAND_PREFIX; open.value = true }
function close(): void { open.value = false }
function finishActivation(result: boolean | Promise<boolean>): void {
  if (typeof result === 'boolean') {
    if (result) close()
    return
  }
  void result.then(accepted => { if (accepted) close() })
}

function onGlobalKeydown(event: KeyboardEvent): void {
  if (matchesKeyboardShortcut(event, OPEN_COMMAND_PALETTE_SHORTCUT, true)) {
    event.preventDefault()
    showCommands()
    return
  }
  if (!matchesKeyboardShortcut(event, OPEN_GLOBAL_SEARCH_SHORTCUT, true)) return
  event.preventDefault()
  show()
}

function onListKeydown(event: KeyboardEvent): void {
  if (event.key === 'ArrowDown') { event.preventDefault(); moveActive(1); return }
  if (event.key === 'ArrowUp') { event.preventDefault(); moveActive(-1); return }
  if (event.key !== 'Enter') return
  event.preventDefault()
  finishActivation(activateCurrent())
}

function activate(id: string): void {
  const target = flatResults.value.find((result) => result.id === id)
  if (target === undefined || target.disabled) return
  const activated = target.activate()
  finishActivation(activated instanceof Promise ? activated : activated !== false)
}

watch(open, (value) => { if (!value) reset() })

onMounted(() => document.addEventListener('keydown', onGlobalKeydown))
onBeforeUnmount(() => document.removeEventListener('keydown', onGlobalKeydown))

defineExpose({ show, close })
</script>

<template>
  <div data-ui="global-search">
    <GcButton size="icon" variant="surface"
      type="button" data-ui="global-search.trigger"
      :aria-label="GLOBAL_SEARCH_COPY.title" :title="SHELL_COPY.search"
      class="xl:w-gc-260 xl:justify-start xl:px-gc-10"
      @click="show"
    >
      <GcIcon name="search" size="control" />
      <span class="hidden min-w-0 truncate text-gc-12_5 xl:inline">{{ SHELL_COPY.search }}</span>
      <kbd aria-hidden="true" class="ml-auto hidden shrink-0 font-mono text-gc-11 xl:inline">{{ keyboardShortcutChord(OPEN_GLOBAL_SEARCH_SHORTCUT, isMacOsPlatform()).join('') }}</kbd>
    </GcButton>
    <GcModal :open="open" :title="commandMode ? GLOBAL_SEARCH_COPY.commandTitle : GLOBAL_SEARCH_COPY.title" @close="close">
      <div data-ui="global-search.body" class="flex w-gc-420 flex-col gap-gc-8">
        <GcToolbar :label="commandMode ? GLOBAL_SEARCH_COPY.commandTitle : GLOBAL_SEARCH_COPY.title" density="compact"><template #start><GcTextInput
          v-model="query" type="text" role="combobox" data-ui="global-search.input" autofocus
          aria-autocomplete="list" autocomplete="off" :aria-expanded="hasResults"
          :aria-controls="hasResults ? listboxId : undefined" :aria-activedescendant="activeOptionId"
          :aria-label="commandMode ? GLOBAL_SEARCH_COPY.commandTitle : GLOBAL_SEARCH_COPY.title"
          :placeholder="commandMode ? GLOBAL_SEARCH_COPY.commandPlaceholder : SHELL_COPY.search"
          surface="raised" class="px-gc-9 py-gc-8 text-gc-13 text-tx focus-visible:outline-ac"
          @keydown="onListKeydown"
        /></template></GcToolbar>
        <p v-if="!commandMode" data-ui="global-search.command-hint" class="px-gc-4 text-gc-11 text-tx3">
          {{ GLOBAL_SEARCH_COPY.commandHint }} <kbd>{{ keyboardShortcutChord(OPEN_COMMAND_PALETTE_SHORTCUT, isMacOsPlatform()).join('') }}</kbd>
        </p>
        <GcEmptyState v-if="!hasResults" data-ui="global-search.empty" icon="search" :line="GLOBAL_SEARCH_COPY.noMatches" />
        <div v-if="hasResults" :id="listboxId" role="listbox" :aria-label="commandMode ? GLOBAL_SEARCH_COPY.commandTitle : GLOBAL_SEARCH_COPY.title" data-ui="global-search.listbox">
          <div v-for="section in sections" :key="section.id" role="group" :aria-label="section.label" data-ui="global-search.section" :data-section="section.id">
            <GcSectionHeader aria-hidden="true" variant="eyebrow" as="h3" :title="section.label" class="px-gc-4 py-gc-4" />
            <GcListRow :full-title="result.label"
              v-for="result in section.results" :id="optionId(indexOf(result.id))" :key="result.id" role="option" data-ui="global-search.result"
              as="div" density="compact" text-wrap="wrap" tabindex="-1" :selected="activeResult?.id === result.id" :disabled="result.disabled"
              :data-active="activeResult?.id === result.id" class="rounded-gc-6"
              @mousedown.prevent @click="activate(result.id)"
              @mouseenter="activeIndex = indexOf(result.id)"
            >
              <template #title><span class="block overflow-hidden text-ellipsis whitespace-nowrap">{{ result.label }}</span></template>
              <template #subtitle><span class="block truncate">{{ result.detail }}</span></template>
              <template v-if="result.shortcut" #meta><kbd class="font-mono">{{ keyboardShortcutChord(result.shortcut, isMacOsPlatform()).join('') }}</kbd></template>
            </GcListRow>
          </div>
        </div>
      </div>
    </GcModal>
  </div>
</template>
