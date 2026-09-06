<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
</script>

<template>
  <GcCard class="!border-dispatch-border !bg-acbg p-gc-14">
    <h2 class="flex items-center gap-gc-8 text-gc-12_5 font-semibold text-ac2">
      <GcIcon name="agents" />
      {{ DASHBOARD_COPY.dispatch }}
    </h2>
    <p class="mt-gc-6 text-gc-11_5 leading-gc-description text-tx2">{{ DASHBOARD_COPY.dispatchDescription }}</p>
    <GcButton variant="ghost" disabled :title="DASHBOARD_COPY.activityEmpty" class="mt-gc-12 w-full !rounded-gc-9 !border-dispatch-button-border !text-gc-12_5 !text-ac2">
      {{ DASHBOARD_COPY.dispatchAction }}
    </GcButton>
  </GcCard>
</template>
