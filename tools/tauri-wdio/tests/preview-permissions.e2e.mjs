import assert from 'node:assert/strict'

const sessionId = process.env.GITVANE_E2E_PREVIEW_SESSION_ID
const endpoint = process.env.GITVANE_E2E_PREVIEW_ENDPOINT
if (!sessionId || !endpoint) throw new Error('A live preview session and endpoint are required')

const PREVIEW_VIEWPORT_FRACTION = 0.5
const PREVIEW_OWNER = 1
const WINDOW_COUNT_WITH_PREVIEW = 2
const GEOLOCATION_DENIED_CODE = 1
const PERMISSION_NAMES = ['camera', 'microphone', 'geolocation', 'notification']
const CAPTURE_KINDS = { camera: 'video', microphone: 'audio' }
const origin = new URL(endpoint).origin

describe('preview child permission requests', () => {
  let mainHandle
  let childHandle
  const completed = new Set()

  before(async () => {
    mainHandle = await browser.getWindowHandle()
    await browser.execute(async (id, fraction, owner) => {
      const invoke = window.__TAURI_INTERNALS__.invoke
      await invoke('set_preview_viewport', {
        sessionId: id,
        owner,
        bounds: {
          x: 0,
          y: 0,
          width: window.innerWidth * fraction,
          height: window.innerHeight * fraction,
        },
      })
      await invoke('open_preview_webview', { sessionId: id, owner, changedPaths: [] })
    }, sessionId, PREVIEW_VIEWPORT_FRACTION, PREVIEW_OWNER)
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
    await browser.$('[data-ui="preview-guest"]').waitForExist()
  })

  after(async () => {
    if (mainHandle) {
      await browser.switchToWindow(mainHandle)
      await browser.execute((id, owner) => window.__TAURI_INTERNALS__.invoke('close_preview_webview', {
        sessionId: id,
        owner,
      }), sessionId, PREVIEW_OWNER)
    }
    assert.equal(PERMISSION_NAMES.length, 4)
    assert.equal(completed.size, PERMISSION_NAMES.length)
    assert.deepEqual([...completed].sort(), [...PERMISSION_NAMES].sort())
  })

  for (const name of PERMISSION_NAMES.filter(name => name in CAPTURE_KINDS)) {
    it(`denies ${name} capture in the preview child`, async () => {
      await browser.switchToWindow(childHandle)
      const result = await browser.executeAsync((capture, done) => {
        if (!navigator.mediaDevices?.getUserMedia) {
          done('unsupported')
          return
        }
        navigator.mediaDevices.getUserMedia({ [capture]: true })
          .then(() => done('granted'), error => done(error.name))
      }, CAPTURE_KINDS[name])
      assert.equal(result, 'NotAllowedError')
      completed.add(name)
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
    completed.add('geolocation')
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
    assert.equal(result, 'denied')
    completed.add('notification')
  })
})
