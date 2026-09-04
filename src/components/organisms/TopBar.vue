<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import SearchField from '@/components/molecules/SearchField.vue'
import { SHELL_COPY } from '@/constants/copy'
import { useShellStore } from '@/stores/shell'

const shell = useShellStore()
</script>

<template>
  <header class="flex h-full items-center gap-gc-14 border-b border-bd bg-topbar px-gc-28">
    <span class="text-gc-15 font-bold">{{ SHELL_COPY.brand }}</span>
    <div class="flex-1" />
    <SearchField class="hidden lg:flex" />
    <GcButton class="!h-gc-36 !rounded-gc-9" @click="shell.setActiveView('repository')">
      <GcIcon name="folder" size="control" />
      {{ SHELL_COPY.open }}
    </GcButton>
    <GcButton variant="primary" disabled :title="SHELL_COPY.cloneUnavailable" class="!h-gc-36 !rounded-gc-9">
      <GcIcon name="clone" size="control" />
      {{ SHELL_COPY.clone }}
    </GcButton>
  </header>
</template>
