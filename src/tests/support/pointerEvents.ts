const DEFAULT_BUTTON = 0
const DEFAULT_BUTTONS = 0

export interface PointerEventOptions {
  pointerId: number
  clientX: number
  clientY: number
  button?: number
  buttons?: number
}

export function pointerEvent(type: string, options: PointerEventOptions): MouseEvent {
  const event = new MouseEvent(type, {
    bubbles: true,
    cancelable: true,
    clientX: options.clientX,
    clientY: options.clientY,
    button: options.button ?? DEFAULT_BUTTON,
    buttons: options.buttons ?? DEFAULT_BUTTONS,
  })
  Object.defineProperty(event, 'pointerId', { value: options.pointerId })
  return event
}
