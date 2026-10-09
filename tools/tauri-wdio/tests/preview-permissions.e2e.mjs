import assert from 'node:assert/strict'

const sessionId = process.env.GITVANE_E2E_PREVIEW_SESSION_ID
const endpoint = process.env.GITVANE_E2E_PREVIEW_ENDPOINT
if (!sessionId || !endpoint) throw new Error('A live preview session and endpoint are required')

const PREVIEW_VIEWPORT_FRACTION = 0.5
const WINDOW_COUNT_WITH_PREVIEW = 2
const GEOLOCATION_DENIED_CODE = 1
const origin = new URL(endpoint).origin

describe('preview child permission requests', () => {
  let mainHandle
  let childHandle

  before(async () => {
    mainHandle = await browser.getWindowHandle()
    await browser.execute(async (id, fraction) => {
      const invoke = window.__TAURI_INTERNALS__.invoke
      await invoke('set_preview_viewport', {
        sessionId: id,
        bounds: {
          x: 0,
          y: 0,
          width: window.innerWidth * fraction,
          height: window.innerHeight * fraction,
        },
      })
      await invoke('open_preview_webview', { sessionId: id })
    }, sessionId, PREVIEW_VIEWPORT_FRACTION)
    await browser.waitUntil(async () => {
      const handles = await browser.getWindowHandles()
      if (handles.length < WINDOW_COUNT_WITH_PREVIEW) return false
      for (const handle of handles) {
        if (handle === mainHandle) continue
        await browser.switchToWindow(handle)
        if ((await browser.getUrl()).startsWith(origin)) {
          childHandle = handle
          return true
        }
      }
      return false
    })
    assert.ok((await browser.getWindowHandles()).length >= WINDOW_COUNT_WITH_PREVIEW)
    assert.ok(childHandle)
  })

  after(async () => {
    await browser.switchToWindow(mainHandle)
    await browser.execute((id) => window.__TAURI_INTERNALS__.invoke('close_preview_webview', {
      sessionId: id,
    }), sessionId)
  })

  for (const kind of ['audio', 'video']) {
    it(`denies ${kind} capture in the preview child`, async () => {
      await browser.switchToWindow(childHandle)
      const result = await browser.executeAsync((capture, done) => {
        navigator.mediaDevices.getUserMedia({ [capture]: true })
          .then(() => done('granted'), error => done(error.name))
      }, kind)
      assert.equal(result, 'NotAllowedError')
    })
  }

  it('denies geolocation in the preview child', async () => {
    await browser.switchToWindow(childHandle)
    const result = await browser.executeAsync((done) => {
      navigator.geolocation.getCurrentPosition(
        () => done('granted'),
        error => done(error.code),
      )
    })
    assert.equal(result, GEOLOCATION_DENIED_CODE)
  })

  it('denies notifications in the preview child', async () => {
    await browser.switchToWindow(childHandle)
    const result = await browser.executeAsync((done) => {
      if (typeof Notification === 'undefined') {
        done('unsupported')
        return
      }
      Notification.requestPermission().then(done)
    })
    assert.ok(result === 'denied' || result === 'unsupported')
  })
})
