<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import EmptyState from '@/components/molecules/EmptyState.vue'
import GcRepositoryStatusGroup from '@/components/molecules/GcRepositoryStatusGroup.vue'
import { useRepositoryStatusGroups } from '@/composables/useRepositoryStatusGroups'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { useRepositoryStore } from '@/stores/repository'

const emit = defineEmits<{ select: [path: string, group: RepositoryStatusGroup] }>()

const store = useRepositoryStore()
const { loadState, error, stagingPending, stagingError } = storeToRefs(store)
const { valid, groups, clean } = useRepositoryStatusGroups()
</script>

<template>
  <GcCard>
    <section :aria-label="REPOSITORY_STATUS_COPY.heading" :aria-busy="loadState === 'loading'" class="font-sans">
      <div class="p-gc-14">
        <GcSectionLabel :label="REPOSITORY_STATUS_COPY.heading" />
      </div>
      <p v-if="stagingError" role="alert" class="p-gc-12 text-gc-13 text-red">{{ stagingError.code }}: {{ stagingError.message }}</p>
      <EmptyState v-if="loadState === 'idle'" icon="repository" :line="REPOSITORY_STATUS_COPY.idle" />
      <EmptyState v-else-if="loadState === 'loading'" icon="clock" :line="REPOSITORY_COPY.loading" />
      <div v-else-if="loadState === 'error'" role="alert">
        <EmptyState icon="failed" :line="REPOSITORY_COPY.errorHeading" :detail="error?.message ?? SHELL_COPY.ipcFailed" />
        <p v-if="error" class="px-gc-14 pb-gc-12 font-mono text-gc-11 text-red">{{ error.code }}</p>
      </div>
      <EmptyState v-else-if="!valid" role="alert" icon="failed" :line="REPOSITORY_STATUS_COPY.unavailable" :detail="SHELL_COPY.invalidDto" />
      <template v-else>
        <EmptyState v-if="clean" icon="check" :line="REPOSITORY_STATUS_COPY.clean" />
        <GcRepositoryStatusGroup v-for="group in groups" :key="group.id" :group="group.id" :label="group.label" :entries="group.entries" @select="emit('select', $event, group.id)">
          <template #actions="{ entry }">
            <GcButton :disabled="stagingPending[stagingKey('file', entry.path)]" :data-staging-verb="group.id === 'staged' ? 'unstage' : 'stage'" @click="store.mutateFile(entry.path, group.id === 'staged' ? 'unstage' : 'stage')">
              {{ group.id === 'staged' ? STAGING_COPY.unstage : STAGING_COPY.stage }}
            </GcButton>
          </template>
        </GcRepositoryStatusGroup>
      </template>
    </section>
  </GcCard>
</template>
