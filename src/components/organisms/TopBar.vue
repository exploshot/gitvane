<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcNavigationHistory from '@/components/molecules/GcNavigationHistory.vue'
import SearchField from '@/components/molecules/SearchField.vue'
import GcWorkspaceTabs from '@/components/organisms/GcWorkspaceTabs.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { SHELL_COPY } from '@/constants/copy'

const { openRepository, opening, error } = useOpenRepository()
</script>

<template>
  <header class="flex h-full items-center gap-gc-14 border-b border-bd bg-topbar px-gc-28">
    <span class="text-gc-15 font-bold">{{ SHELL_COPY.brand }}</span>
    <GcNavigationHistory />
    <GcWorkspaceTabs />
    <div class="flex-1" />
    <SearchField class="hidden lg:flex" />
    <span v-if="error" role="alert" class="text-gc-12 text-red">{{ error }}</span>
    <GcButton class="!h-gc-36 !rounded-gc-9" :disabled="opening" @click="openRepository">
      <GcIcon name="folder" size="control" />
      {{ SHELL_COPY.open }}
    </GcButton>
    <GcButton variant="primary" disabled :title="SHELL_COPY.cloneUnavailable" class="!h-gc-36 !rounded-gc-9">
      <GcIcon name="clone" size="control" />
      {{ SHELL_COPY.clone }}
    </GcButton>
  </header>
</template>
