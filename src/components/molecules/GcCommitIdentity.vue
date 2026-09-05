<script setup lang="ts">
import { computed } from 'vue'

import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import { relativeLong } from '@/composables/useRelativeTime'
import { signatureInitials, signatureLabel } from '@/composables/useSignature'
import { REPOSITORY_COPY } from '@/constants/copy'
import type { Signature } from '@/types/generated/bindings'

const props = defineProps<{ signature: Signature; now: number }>()

const name = computed(() => signatureLabel(props.signature))
const initials = computed(() => signatureInitials(props.signature))
const committed = computed(() => REPOSITORY_COPY.committed(relativeLong(props.signature.timestamp, props.now)))
</script>

<template>
  <div class="flex items-center gap-gc-9 leading-gc-identity">
    <GcUserAvatar :initials="initials" :label="name" size="detail" />
    <div class="min-w-0">
      <p class="truncate text-gc-12_5 font-semibold text-tx">{{ name }}</p>
      <p class="text-gc-11_5 text-tx3">{{ committed }}</p>
    </div>
  </div>
</template>
