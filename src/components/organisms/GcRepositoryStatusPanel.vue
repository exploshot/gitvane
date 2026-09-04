<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import EmptyState from '@/components/molecules/EmptyState.vue'
import GcRepositoryStatusGroup from '@/components/molecules/GcRepositoryStatusGroup.vue'
import { useRepositoryStatusGroups } from '@/composables/useRepositoryStatusGroups'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { useRepositoryStore } from '@/stores/repository'

const { loadState, error } = storeToRefs(useRepositoryStore())
const { valid, groups, clean } = useRepositoryStatusGroups()
</script>

<template>
  <GcCard>
    <section :aria-label="REPOSITORY_STATUS_COPY.heading" :aria-busy="loadState === 'loading'" class="font-sans">
      <div class="p-gc-14">
        <GcSectionLabel :label="REPOSITORY_STATUS_COPY.heading" />
      </div>
      <EmptyState v-if="loadState === 'idle'" icon="repository" :line="REPOSITORY_STATUS_COPY.idle" />
      <EmptyState v-else-if="loadState === 'loading'" icon="clock" :line="REPOSITORY_COPY.loading" />
      <div v-else-if="loadState === 'error'" role="alert">
        <EmptyState icon="failed" :line="REPOSITORY_COPY.errorHeading" :detail="error?.message ?? SHELL_COPY.ipcFailed" />
        <p v-if="error" class="px-gc-14 pb-gc-12 font-mono text-gc-11 text-red">{{ error.code }}</p>
      </div>
      <EmptyState v-else-if="!valid" role="alert" icon="failed" :line="REPOSITORY_STATUS_COPY.unavailable" :detail="SHELL_COPY.invalidDto" />
      <template v-else>
        <EmptyState v-if="clean" icon="check" :line="REPOSITORY_STATUS_COPY.clean" />
        <GcRepositoryStatusGroup v-for="group in groups" :key="group.id" :group="group.id" :label="group.label" :entries="group.entries" />
      </template>
    </section>
  </GcCard>
</template>
