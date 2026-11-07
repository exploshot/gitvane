import { createPinia } from 'pinia'
import { createApp } from 'vue'
import { listen } from '@tauri-apps/api/event'
import { isTauri } from '@tauri-apps/api/core'

import App from './App.vue'
import { queryHostPlatform } from '@/api/hostPlatform'
import { provideHostPlatform } from '@/composables/usePlatform'
import { MESSAGE_COPY } from '@/constants/messages'
import { useMessagesStore } from '@/stores/messages'
import { useProfileWriterStore } from '@/stores/profileWriter'
import { errorMessage } from '@/utils/ipcError'
import './styles/tailwind.css'

const pinia = createPinia()
const app = createApp(App).use(pinia)
const messages = useMessagesStore(pinia)
const LEASE_REINITIALIZED_EVENT = 'repository-lease-reinitialized'
const BUS_RECONCILE_FAILED_EVENT = 'agent-bus-reconcile-failed'
function reportFailure(reason: unknown): void {
  const detail = errorMessage(reason, MESSAGE_COPY.runtimeFailure)
  messages.add({ key: 'runtime:application', identity: { kind: 'message', subject: 'runtime:application' },
    severity: 'error', source: MESSAGE_COPY.runtimeSource, text: MESSAGE_COPY.runtimeFailure, detail })
}
app.config.errorHandler = reportFailure
window.addEventListener('unhandledrejection', event => reportFailure(event.reason))
if (isTauri()) void listen<unknown>(LEASE_REINITIALIZED_EVENT, event => {
  if (typeof event.payload !== 'string' || event.payload.length === 0) return
  messages.add({ key: `repository-lease-reinitialized:${event.payload}`, severity: 'info',
    source: MESSAGE_COPY.runtimeSource, text: MESSAGE_COPY.leaseReinitialized,
    detail: `${MESSAGE_COPY.leaseBackup}: ${event.payload}` })
}).catch(reportFailure)
if (isTauri()) void listen<unknown>(BUS_RECONCILE_FAILED_EVENT, event => {
  messages.add({ key: BUS_RECONCILE_FAILED_EVENT, identity: { kind: 'message', subject: BUS_RECONCILE_FAILED_EVENT },
    severity: 'error', source: MESSAGE_COPY.runtimeSource, text: MESSAGE_COPY.busReconcileFailed,
    detail: typeof event.payload === 'string' ? event.payload : undefined })
}).catch(reportFailure)
async function bootstrap(): Promise<void> {
  provideHostPlatform(app, await queryHostPlatform())
  app.mount('#app')
  useProfileWriterStore(pinia).start()
}
void bootstrap().catch(reportFailure)
