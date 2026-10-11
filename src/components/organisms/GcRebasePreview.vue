<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { REBASE_COPY } from '@/constants/rebase'
import { REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'

const { repoPath, commitGraph } = storeToRefs(useRepositoryStore())
const { sessions } = storeToRefs(useRebaseStore())
const plan = computed(() => repoPath.value === null ? null : sessions.value[repoPath.value]?.plan)
const commits = computed(() => new Map(commitGraph.value.map((commit) => [commit.sha, commit])))
const rows = computed(() => plan.value?.steps.filter((step) =>
  step.action !== 'drop' && step.action !== 'squash' && step.action !== 'fixup',
).map((step) => ({
  oid: step.commitOid,
  message: step.action === 'reword' ? step.message : commits.value.get(step.commitOid)?.summary,
})).reverse() ?? [])
</script>

<template>
  <section :aria-label="REPOSITORY_SURFACE_COPY.preview">
    <header class="border-b border-bd px-gc-18 py-gc-14">
      <GcSectionHeader variant="eyebrow" :title="REPOSITORY_SURFACE_COPY.preview" />
    </header>
    <div class="px-gc-18 py-gc-16">
      <GcEmptyState v-if="!plan" icon="branch" :line="REPOSITORY_SURFACE_COPY.noPreview" />
      <GcEmptyState v-else-if="rows.length === 0" icon="branch" :line="REBASE_COPY.empty" />
      <ol v-else class="flex flex-col gap-gc-12 border-l border-ac pl-gc-18">
        <li v-for="row in rows" :key="row.oid" class="text-gc-12_5 text-tx">
          {{ row.message ?? '' }}
        </li>
      </ol>
    </div>
  </section>
</template>
