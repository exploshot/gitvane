<script setup lang="ts">
import { ICON_SIZES } from '@/constants/shell'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{ name: IconName; size?: keyof typeof ICON_SIZES }>(), { size: 'default' })

const paths: Record<IconName, string> = {
  home: 'M3 10.5 12 3l9 7.5 M5 9.8V20a1 1 0 0 0 1 1h3.5v-5.5h5V21H18a1 1 0 0 0 1-1V9.8',
  repository: 'M8.2 6a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0 M8.2 18a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0 M20.2 8a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0 M6 8.2v7.6M8.1 6.6h5.3a2.6 2.6 0 0 1 2.6 2.6v.4M8 18h5.9a2.6 2.6 0 0 0 2.6-2.6',
  pullRequests: 'M8.4 6a2.4 2.4 0 1 1-4.8 0 2.4 2.4 0 0 1 4.8 0 M8.4 18a2.4 2.4 0 1 1-4.8 0 2.4 2.4 0 0 1 4.8 0 M6 8.4v7.2 M20.4 18a2.4 2.4 0 1 1-4.8 0 2.4 2.4 0 0 1 4.8 0 M18 15.6V11a4 4 0 0 0-4-4h-3 M13 4l-2 3 2 3',
  agents: 'M8.5 6h7A2.5 2.5 0 0 1 18 8.5v7a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 15.5v-7A2.5 2.5 0 0 1 8.5 6Z M14.2 12a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0 M9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3',
  search: 'M18 11a7 7 0 1 1-14 0 7 7 0 0 1 14 0 M20 20l-3.2-3.2',
  settings: 'M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0 M19.4 15a1.7 1.7 0 0 0 .3 1.9 2 2 0 1 1-2.8 2.8 1.7 1.7 0 0 0-2.9 1.2 2 2 0 1 1-4 0 1.7 1.7 0 0 0-2.9-1.2 2 2 0 1 1-2.8-2.8A1.7 1.7 0 0 0 2 15a2 2 0 1 1 0-4 1.7 1.7 0 0 0 1.5-2.9 2 2 0 1 1 2.8-2.8A1.7 1.7 0 0 0 9 6.6a2 2 0 1 1 4 0 1.7 1.7 0 0 0 2.9 1.2 2 2 0 1 1 2.8 2.8A1.7 1.7 0 0 0 22 11a2 2 0 1 1 0 4Z',
  folder: 'M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z',
  branch: 'M8 6a2 2 0 1 1-4 0 2 2 0 0 1 4 0 M8 18a2 2 0 1 1-4 0 2 2 0 0 1 4 0 M20 8a2 2 0 1 1-4 0 2 2 0 0 1 4 0 M6 8v8M8 6h6a2 2 0 0 1 2 2',
  clone: 'M6 3v12M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 3a3 3 0 1 0 0 0ZM18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm0 0a9 9 0 0 1-9 9',
  check: 'M20 6 9 17l-5-5',
  clock: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M12 8v4l2 2',
  warning: 'M12 9v4M12 17h.01M10.3 3.9 2 18a2 2 0 0 0 1.7 3h16.6a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z',
  failed: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M15 9l-6 6M9 9l6 6',
  remote: 'M5 4h14a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z M7 8h.01 M7 12v4a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2 M7 18v2',
  tag: 'M3 11V5a2 2 0 0 1 2-2h6l9 9-8 8-9-9Z M9.3 8a1.3 1.3 0 1 1-2.6 0 1.3 1.3 0 0 1 2.6 0',
  stash: 'M4 8h16M4 8l3-3h10l3 3M6 8v9a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V8M10 12h4',
  worktree: 'M5.5 4h4A1.5 1.5 0 0 1 11 5.5v4A1.5 1.5 0 0 1 9.5 11h-4A1.5 1.5 0 0 1 4 9.5v-4A1.5 1.5 0 0 1 5.5 4Z M14.5 4h4A1.5 1.5 0 0 1 20 5.5v4A1.5 1.5 0 0 1 18.5 11h-4A1.5 1.5 0 0 1 13 9.5v-4A1.5 1.5 0 0 1 14.5 4Z M10 14h4a1.5 1.5 0 0 1 1.5 1.5v3A1.5 1.5 0 0 1 14 20h-4a1.5 1.5 0 0 1-1.5-1.5v-3A1.5 1.5 0 0 1 10 14Z',
  merge: 'M9.4 18a2.4 2.4 0 1 1-4.8 0 2.4 2.4 0 0 1 4.8 0 M9.4 6a2.4 2.4 0 1 1-4.8 0 2.4 2.4 0 0 1 4.8 0 M19.4 7a2.4 2.4 0 1 1-4.8 0 2.4 2.4 0 0 1 4.8 0 M7 8.4v7.2M17 9.4v1a4 4 0 0 1-4 4H9',
  plus: 'M12 5v14M5 12h14',
  file: 'M14 3v4a1 1 0 0 0 1 1h4 M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2Z',
  copy: 'M8 8h12v12H8Z M16 8V4H4v12h4',
  chevron: 'm6 9 6 6 6-6',
  close: 'M6 6l12 12M18 6l-12 12',
  spinner: 'M12 3a9 9 0 1 0 9 9',
}
</script>

<template>
  <svg
    :class="ICON_SIZES[size]"
    class="shrink-0 fill-none stroke-current [stroke-linecap:round] [stroke-linejoin:round] [stroke-width:var(--gc-icon-stroke)]"
    viewBox="0 0 24 24"
    aria-hidden="true"
    focusable="false"
  >
    <path :d="paths[name]" />
  </svg>
</template>
