<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed } from 'vue'

import GcWorkingTreeHeader from '@/components/molecules/GcWorkingTreeHeader.vue'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { workingTreeRows } from '@/composables/useWorkingTreeRows'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import type { RepositoryStatus } from '@/types/generated/bindings'

const props = defineProps<{ status: RepositoryStatus }>()

const rows = computed(() => workingTreeRows(props.status.entries))
</script>

<template>
  <section :aria-label="REPOSITORY_STATUS_COPY.heading" class="flex min-w-0 flex-col">
    <GcWorkingTreeHeader />
    <GcEmptyState v-if="rows.length === 0" icon="check" :line="REPOSITORY_STATUS_COPY.clean" />
    <ul v-else>
      <GcWorkingTreeRow
        v-for="row in rows"
        :key="row.key"
        :group="row.group"
        :entry="row.entry"
        :status="row.status"
        :label="row.label"
        :selected="false"
        :interactive="false"
      />
    </ul>
  </section>
</template>
