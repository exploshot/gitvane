import { defineComponent, useId, watch } from 'vue'
import type { PropType } from 'vue'
import { MESSAGE_COPY } from '@/constants/messages'
import { useMessagesStore } from '@/stores/messages'
import type { MessageSeverity } from '@/stores/messages'

export default defineComponent({
  name: 'GcMessageRelay',
  props: {
    message: { type: String as PropType<string | null | undefined>, default: null },
    source: { type: String, default: MESSAGE_COPY.operationSource },
    severity: { type: String as PropType<MessageSeverity>, default: 'error' },
  },
  setup(props) {
    const messages = useMessagesStore()
    const id = useId()
    watch(() => props.message, message => {
      if (!message) return
      if (messages.items.some(item => item.text === message && item.source === MESSAGE_COPY.backgroundSource)) return
      messages.add({ key: `${id}:${message}`, severity: props.severity, source: props.source, text: message })
    }, { immediate: true })
    return () => null
  },
})
