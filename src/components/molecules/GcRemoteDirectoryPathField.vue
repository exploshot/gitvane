<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import type { RemoteHostCoordinates } from '@/composables/useRemoteDirectoryBrowser'
import { useRemoteDirectoryBrowser } from '@/composables/useRemoteDirectoryBrowser'
import { useDebouncedFn } from '@/composables/useDebouncedFn'
import {
  joinRemoteDirectoryChild, parentOfRemoteDirectoryPath, REMOTE_CONNECT_COPY as copy,
  remoteDirectoryCurrentPathLabel, REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS, REMOTE_DIRECTORY_HOME,
  splitRemoteDirectoryPath,
} from '@/constants/remoteConnect'
import type { RemoteDirectoryEntry } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  modelValue: string
  disabled?: boolean
  invalid?: boolean
  describedBy?: string
  placeholder?: string
  dataUi: string
  coordinates: RemoteHostCoordinates | null
}>(), { disabled: false, invalid: false, describedBy: undefined, placeholder: undefined })

const emit = defineEmits<{ 'update:modelValue': [string] }>()

const browser = useRemoteDirectoryBrowser()
const inputEl = ref<HTMLInputElement | null>(null)
const panelOpen = ref(false)
const highlightedIndex = ref(-1)
const listboxId = `remote-directory-listbox-${useId()}`
const currentPathId = `remote-directory-current-path-${useId()}`

let lastRequestedParent: string | null = null
let requestSequence = 0

const browsable = computed(() => props.coordinates !== null && props.coordinates.host.trim().length > 0)

const visibleEntries = computed<RemoteDirectoryEntry[]>(() => {
  const current = browser.listing.value
  if (current === null) return []
  const directories = current.entries
    .filter(entry => entry.kind === 'directory')
    .slice()
    .sort((a, b) => a.name.localeCompare(b.name))
  const prefix = splitRemoteDirectoryPath(props.modelValue)?.prefix ?? ''
  return prefix.length === 0 ? directories : directories.filter(entry => entry.name.startsWith(prefix))
})

const currentPathLabel = computed(() => remoteDirectoryCurrentPathLabel(browser.listing.value?.path ?? null))
const canGoUp = computed(() => browser.listing.value !== null && browser.listing.value.path !== '/')

function optionId(index: number): string {
  return `${listboxId}-option-${index}`
}

async function runList(path: string, forceRefresh = false): Promise<void> {
  if (props.coordinates === null) return
  const sequence = ++requestSequence
  lastRequestedParent = path
  await browser.list(props.coordinates, path, { forceRefresh })
  if (sequence !== requestSequence) return
  highlightedIndex.value = visibleEntries.value.length > 0 ? 0 : -1
}

const debouncedFetch = useDebouncedFn((path: string) => { void runList(path) }, REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)

watch(() => [props.coordinates?.host, props.coordinates?.user, props.coordinates?.port], () => {
  requestSequence += 1
  debouncedFetch.cancel()
  lastRequestedParent = null
  highlightedIndex.value = -1
  browser.reset()
  if (!panelOpen.value) return
  const split = splitRemoteDirectoryPath(props.modelValue)
  if (!browsable.value || split === null) {
    panelOpen.value = false
    return
  }
  void runList(split.parent)
}, { flush: 'sync' })

async function openBrowse(): Promise<void> {
  if (!browsable.value) return
  debouncedFetch.cancel()
  emit('update:modelValue', REMOTE_DIRECTORY_HOME)
  panelOpen.value = true
  await runList(REMOTE_DIRECTORY_HOME, true)
}

async function descendInto(entry: RemoteDirectoryEntry): Promise<void> {
  const current = browser.listing.value
  if (current === null) return
  const child = joinRemoteDirectoryChild(current.path, entry.name)
  if (entry.isGitRepository) {
    emit('update:modelValue', child)
    panelOpen.value = false
    await nextTick()
    inputEl.value?.focus()
    return
  }
  emit('update:modelValue', `${child}/`)
  await runList(child)
}

async function goUp(): Promise<void> {
  const current = browser.listing.value
  if (current === null || current.path === '/') return
  const parent = parentOfRemoteDirectoryPath(current.path)
  emit('update:modelValue', parent === '/' ? '/' : `${parent}/`)
  await runList(parent)
}

function onInput(event: Event): void {
  const value = (event.target as HTMLInputElement).value
  emit('update:modelValue', value)
  const split = splitRemoteDirectoryPath(value)
  if (split === null || !browsable.value) { panelOpen.value = false; return }
  panelOpen.value = true
  if (split.parent === lastRequestedParent) {
    debouncedFetch.cancel()
    if (browser.state.value === 'idle') {
      void runList(split.parent)
      return
    }
    highlightedIndex.value = visibleEntries.value.length > 0 ? 0 : -1
    return
  }
  requestSequence += 1
  highlightedIndex.value = -1
  browser.reset()
  debouncedFetch.run(split.parent)
}

function moveHighlight(delta: number): void {
  if (visibleEntries.value.length === 0) return
  const next = highlightedIndex.value < 0 ? 0 : highlightedIndex.value + delta
  highlightedIndex.value = Math.max(0, Math.min(visibleEntries.value.length - 1, next))
}

function onKeydown(event: KeyboardEvent): void {
  if (!panelOpen.value) return
  if (event.key === 'ArrowDown') { event.preventDefault(); moveHighlight(1); return }
  if (event.key === 'ArrowUp') { event.preventDefault(); moveHighlight(-1); return }
  if (event.key === 'Home') { event.preventDefault(); highlightedIndex.value = visibleEntries.value.length > 0 ? 0 : -1; return }
  if (event.key === 'End') { event.preventDefault(); highlightedIndex.value = visibleEntries.value.length - 1; return }
  if (event.key === 'Enter') {
    const entry = visibleEntries.value[highlightedIndex.value]
    if (entry === undefined) return
    event.preventDefault()
    void descendInto(entry)
    return
  }
  if (event.key === 'Escape') {
    event.stopPropagation()
    event.preventDefault()
    panelOpen.value = false
  }
}

function onBlur(): void {
  panelOpen.value = false
}

function focus(): void {
  inputEl.value?.focus()
}

defineExpose({ focus })
</script>

<template>
  <div class="flex min-w-0 flex-col gap-gc-4" data-ui="remote-connect.directory-field">
    <div class="flex min-w-0 gap-gc-6">
      <input
        ref="inputEl" type="text" required :value="modelValue" :placeholder="placeholder" :disabled="disabled"
        :data-ui="dataUi" :aria-invalid="invalid" :aria-describedby="describedBy" role="combobox" aria-autocomplete="list"
        :aria-expanded="panelOpen" :aria-controls="listboxId"
        :aria-activedescendant="highlightedIndex >= 0 ? optionId(highlightedIndex) : undefined"
        class="min-w-0 flex-1 rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
        autocomplete="off" spellcheck="false"
        @input="onInput" @keydown="onKeydown" @blur="onBlur"
      >
      <button
        type="button" data-ui="remote-connect.directory-browse" :disabled="disabled || !browsable"
        :aria-label="copy.pathBrowseLabel"
        class="shrink-0 rounded-gc-6 border border-bd px-gc-8 text-gc-11_5 text-tx2 hover:bg-elev disabled:opacity-dimmed"
        @mousedown.prevent @click="openBrowse"
      >
        {{ copy.pathBrowse }}
      </button>
    </div>

    <div v-if="panelOpen" class="flex flex-col gap-gc-6 rounded-gc-6 border border-bd bg-elev p-gc-8" data-ui="remote-connect.directory-picker">
      <div class="flex items-center gap-gc-6">
        <button
          type="button" data-ui="remote-connect.directory-up" :disabled="!canGoUp" :aria-label="copy.pickerUpLabel"
          class="shrink-0 rounded-gc-4 p-gc-2 hover:bg-panel disabled:opacity-dimmed" @mousedown.prevent @click="goUp"
        >
          <GcIcon name="chevron" size="tiny" class="rotate-180" />
        </button>
        <span :id="currentPathId" data-ui="remote-connect.directory-current-path" class="min-w-0 flex-1 truncate text-gc-11_5 text-tx2">
          {{ currentPathLabel }}
        </span>
      </div>

      <p v-if="browser.state.value === 'loading'" role="status" data-ui="remote-connect.directory-loading" class="text-gc-11_5 text-tx3">
        {{ copy.pickerLoading }}
      </p>

      <p v-else-if="browser.state.value === 'error'" role="alert" data-ui="remote-connect.directory-error" class="text-gc-11_5 text-red">
        {{ copy.pickerFailurePrefix }} {{ browser.errorMessage.value }}
      </p>

      <template v-else>
        <p v-if="visibleEntries.length === 0" data-ui="remote-connect.directory-empty" class="text-gc-11_5 text-tx3">
          {{ copy.pickerEmpty }}
        </p>
        <ul
          v-else :id="listboxId" role="listbox" :aria-labelledby="currentPathId" data-ui="remote-connect.directory-list"
          class="flex max-h-gc-150 flex-col gap-gc-2 overflow-y-auto"
        >
          <li
            v-for="(entry, index) in visibleEntries" :key="entry.name" :id="optionId(index)" role="option"
            :aria-selected="index === highlightedIndex" data-ui="remote-connect.directory-entry"
            :data-repository="entry.isGitRepository" :data-highlighted="index === highlightedIndex"
            class="flex cursor-pointer items-center gap-gc-6 rounded-gc-4 px-gc-6 py-gc-4 text-gc-12"
            :class="index === highlightedIndex ? 'bg-ac text-on-accent' : 'text-tx2 hover:bg-panel'"
            @mousedown.prevent @click="descendInto(entry)" @mouseenter="highlightedIndex = index"
          >
            <GcIcon :name="entry.isGitRepository ? 'repository' : 'folder'" size="tiny" />
            <span class="min-w-0 truncate">{{ entry.name }}</span>
            <span v-if="entry.isGitRepository" class="ml-auto shrink-0 text-gc-10_5" data-ui="remote-connect.directory-repository-badge">
              {{ copy.pickerRepositoryBadge }}
            </span>
          </li>
        </ul>
        <p v-if="browser.listing.value?.truncated === true" role="status" data-ui="remote-connect.directory-truncated" class="text-gc-10_5 text-tx3">
          {{ copy.pickerTruncated }}
        </p>
      </template>
      <p class="text-gc-10_5 text-tx3">{{ copy.pickerHiddenEntriesHint }}</p>
    </div>
  </div>
</template>
