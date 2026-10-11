import { createPinia } from 'pinia'
import { createApp } from 'vue'

import App from './App.vue'
import { MESSAGE_COPY } from '@/constants/messages'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'
import './styles/tailwind.css'

const pinia = createPinia()
const app = createApp(App).use(pinia)
const messages = useMessagesStore(pinia)
function reportFailure(reason: unknown): void {
  const detail = errorMessage(reason, MESSAGE_COPY.runtimeFailure)
  messages.add({ key: `runtime:${detail}`, identity: { kind: 'message', subject: `runtime:${detail}` },
    severity: 'error', source: MESSAGE_COPY.runtimeSource, text: MESSAGE_COPY.runtimeFailure, detail })
}
app.config.errorHandler = reportFailure
window.addEventListener('unhandledrejection', event => reportFailure(event.reason))
app.mount('#app')
