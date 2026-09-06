<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref, watch } from 'vue'

import GcFileSearch from '@/components/molecules/GcFileSearch.vue'
import { useFuzzyFileSearch } from '@/composables/useFuzzyFileSearch'
import { FILE_SEARCH_COPY } from '@/constants/fileSearch'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcWorkingTreeHeader from '@/components/molecules/GcWorkingTreeHeader.vue'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'
import { useWorkingTreeRows } from '@/composables/useWorkingTreeRows'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import { useRepositoryStore } from '@/stores/repository'

withDefaults(defineProps<{ selectedKey?: string | null }>(), { selectedKey: null })

const emit = defineEmits<{ select: [path: string, group: RepositoryStatusGroup] }>()

const store = useRepositoryStore()
const { loadState, error, stagingPending, stagingError } = storeToRefs(store)
const { valid, rows, clean } = useWorkingTreeRows()
const { query, filtered } = useFuzzyFileSearch(rows, row => [row.entry.path, row.entry.origPath].filter((path): path is string => typeof path === 'string'))
watch(() => [store.activeTabId, store.repoPath], (current, previous) => {
  if (previous && current.every((value, index) => value === previous[index])) return
  query.value = '' })
const listRef = ref<HTMLElement | null>(null)
const scrollbarWidth = useScrollbarWidth(listRef)
</script>

<template>
  <section
    :aria-label="REPOSITORY_STATUS_COPY.heading"
    :aria-busy="loadState === 'loading'"
    class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg font-sans"
  >
    <p v-if="stagingError" role="alert" class="shrink-0 border-b border-bd px-gc-8 py-gc-6 text-gc-11_5 text-red">{{ stagingError.code }}: {{ stagingError.message }}</p>
    <template v-if="loadState === 'ready' && valid">
      <GcFileSearch v-model="query" :matched="filtered.length" :total="rows.length" />
      <p v-if="!clean && query.trim() && !filtered.length" class="p-gc-12 text-gc-12 text-tx3">{{ FILE_SEARCH_COPY.empty }}</p>
      <GcWorkingTreeHeader :style="{ marginRight: `${scrollbarWidth}px` }" />
      <div v-if="clean" data-ui="working-tree-notice" class="min-h-0 flex-1 overflow-y-auto">
        <GcEmptyState icon="check" :line="REPOSITORY_STATUS_COPY.clean" />
      </div>
      <ul v-else ref="listRef" data-ui="working-tree-scroll" class="min-h-0 flex-1 overflow-y-auto">
        <GcWorkingTreeRow
          v-for="row in filtered"
          :key="row.key"
          :group="row.group"
          :entry="row.entry"
          :status="row.status"
          :label="row.label"
          :selected="selectedKey === row.key"
          @select="emit('select', row.entry.path, row.group)"
        >
          <template #actions="{ entry }">
            <GcButton
              size="row"
              :disabled="stagingPending[stagingKey('file', entry.path)]"
              :data-staging-verb="row.group === 'staged' ? 'unstage' : 'stage'"
              @click="store.mutateFile(entry.path, row.group === 'staged' ? 'unstage' : 'stage')"
            >
              {{ row.group === 'staged' ? STAGING_COPY.unstage : STAGING_COPY.stage }}
            </GcButton>
          </template>
        </GcWorkingTreeRow>
      </ul>
    </template>
    <div v-else data-ui="working-tree-notice" class="min-h-0 flex-1 overflow-y-auto">
      <GcEmptyState v-if="loadState === 'idle'" icon="repository" :line="REPOSITORY_STATUS_COPY.idle" />
      <GcEmptyState v-else-if="loadState === 'loading'" icon="clock" :line="REPOSITORY_COPY.loading" />
      <div v-else-if="loadState === 'error'" role="alert">
        <GcEmptyState icon="failed" :line="REPOSITORY_COPY.errorHeading" :detail="error?.message ?? SHELL_COPY.ipcFailed" />
        <p v-if="error" class="px-gc-8 pb-gc-12 font-mono text-gc-11 text-red">{{ error.code }}</p>
      </div>
      <GcEmptyState v-else role="alert" icon="failed" :line="REPOSITORY_STATUS_COPY.unavailable" :detail="SHELL_COPY.invalidDto" />
    </div>
  </section>
</template>
