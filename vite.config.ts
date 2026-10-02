import { fileURLToPath, URL } from 'node:url'

import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vitest/config'

const QA_MODE = 'qa'
const VITE_ENV_PREFIX = 'VITE_'
const TAURI_ENV_PREFIX = 'TAURI_ENV_'
const QA_PORT = 5174
const DEV_PORT = 5173

export default defineConfig(({ command, mode }) => ({
  plugins: [
    vue(),
    ...(command === 'serve' && mode === QA_MODE ? [{
      name: 'ngg-qa-ipc',
      apply: 'serve' as const,
      transformIndexHtml: {
        order: 'pre' as const,
        handler() {
          return [{
            tag: 'script',
            attrs: { type: 'module', src: '/qa/ipc-mock.ts' },
            injectTo: 'head-prepend' as const,
          }]
        },
      },
    }] : []),
  ],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  clearScreen: false,
  envPrefix: [VITE_ENV_PREFIX, TAURI_ENV_PREFIX],
  server: {
    port: mode === QA_MODE ? QA_PORT : DEV_PORT,
    strictPort: true,
  },
  test: {
    environment: 'jsdom',
    include: ['src/**/*.spec.ts', 'src/**/*.test.ts'],
    setupFiles: ['src/tests/jobIdSetup.ts'],
  },
}))
