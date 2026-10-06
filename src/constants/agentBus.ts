export const AGENT_BUS_PAGE_LIMIT = 50
export const AGENT_BUS_PROBE_LIMIT = 1
export const AGENT_BUS_RECENT_SEQUENCE = -1
export const AGENT_BUS_INITIAL_SEQUENCE = 0
export const AGENT_BUS_FOCUS_PAGE_BUDGET = 20
export const AGENT_BUS_UNAVAILABLE_CODES = new Set([
  'agent_bus_storage_unavailable', 'agent_bus_unknown_principal', 'ipc',
])

export const AGENT_BUS_COPY = {
  title: 'Messages',
  unavailable: 'Agent messaging unavailable',
  unavailableDetail: 'The agent bus has no registered GUI mailbox for this session.',
  loading: 'Loading messages…',
  failed: 'Messages could not be loaded.',
  empty: 'No messages yet.',
  more: 'Load more messages',
  selectThread: 'Select a conversation.',
  reply: 'Reply',
  replyPlaceholder: 'Write a message',
  send: 'Send',
  sending: 'Sending…',
  mailbox: 'Mailbox mode',
  accept: 'Accept',
  hold: 'Hold',
  refuse: 'Refuse',
  unknownMode: 'Choose a mode',
  retry: 'Retry',
  openReviewThread: 'Open in agent messages',
  reviewBridgeFailed: 'Review thread could not be opened in agent messages.',
  releaseHeld: 'Release held message',
  receipt: 'Delivery receipts',
  deliveryState: {
    pending: 'Pending',
    held: 'Held',
    leased: 'In delivery',
    acked: 'Delivered',
    dead: 'Delivery failed',
    refused: 'Refused',
  },
} as const
