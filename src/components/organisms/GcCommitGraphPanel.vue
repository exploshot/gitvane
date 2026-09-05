<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import { useRepositoryStore } from '@/stores/repository'

defineProps<{ now: number }>()

const store = useRepositoryStore()
const { commitGraph, refsBySha, selectedSha, loadState, status } = storeToRefs(store)

const changeCount = computed(() => status.value?.entries.length ?? 0)

function onSelect(sha: string): void {
  void store.selectCommit(sha)
}
</script>

<template>
  <section class="flex min-w-0 flex-1 flex-col bg-bg">
    <GcCommitGraphHeader />
    <GcUncommittedRow
      v-if="loadState === 'ready'"
      :change-count="changeCount"
      :selected="selectedSha === null"
      @select="store.selectUncommitted()"
    />
    <GcCommitGraphView class="min-h-0 flex-1">
      <GcCommitGraphList
        :commits="commitGraph"
        :refs-by-sha="refsBySha"
        :selected-sha="selectedSha"
        :now="now"
        class="min-h-0 flex-1"
        @select="onSelect"
      />
    </GcCommitGraphView>
  </section>
</template>
