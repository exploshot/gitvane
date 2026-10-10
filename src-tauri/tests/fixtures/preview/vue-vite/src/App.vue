<script setup lang="ts">
import { ref } from 'vue'
import ReviewCard from './ReviewCard.vue'

const count = ref(0)
const shown = ref(true)
</script>

<template>
  <main>
    <button @click="count++">Count {{ count }}</button>
    <button @click="shown = !shown">Toggle card</button>
    <ReviewCard v-if="shown" label="first" />
    <ReviewCard v-if="shown" label="second" />
  </main>
</template>
