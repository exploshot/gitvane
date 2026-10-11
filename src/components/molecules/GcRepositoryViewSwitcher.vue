<script setup lang="ts">
import { computed } from 'vue'

import GcTabs from '@/components/molecules/GcTabs.vue'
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
const tabOptions = computed(() => tabs.value.map(tab => ({ id: tab.id, label: tab.label, icon: tab.icon, title: tab.title,
  iconDataUi: 'repo.view-switcher.icon', attributes: { 'data-repository-surface': tab.id },
  warning: tab.id === CONFLICTS_VIEW_TAB.id,
  count: tab.id === CONFLICTS_VIEW_TAB.id ? props.conflictCount : null, countDataUi: 'repo.view-switcher.count' })))
</script>

<template>
  <GcTabs class="view-switcher" data-ui="repo.view-switcher" :label="copy.views" :tabs="tabOptions"
    :model-value="surface" size="compact" activation="manual" @update:model-value="emit('select', $event)" />
</template>

<style scoped>
.view-switcher { white-space: nowrap; }
</style>
