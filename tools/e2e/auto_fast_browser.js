(() => {
  const schemaVersion = 1
  const pollMilliseconds = 100
  const uiTimeoutMilliseconds = 8_000
  const expectedNames = ['small', 'medium']
  const state = { kind: 'idle' }
  const pause = () => new Promise(resolve => setTimeout(resolve, pollMilliseconds))
  const invoke = window.__TAURI_INTERNALS__?.invoke
  if (typeof invoke !== 'function') throw Error('Tauri IPC is unavailable')

  async function element(selector) {
    const started = performance.now()
    while (performance.now() - started < uiTimeoutMilliseconds) {
      const matches = document.querySelectorAll(selector)
      if (matches.length === 1) return matches[0]
      if (matches.length > 1) throw Error(`Ambiguous UI control: ${selector}`)
      await pause()
    }
    throw Error(`UI control unavailable: ${selector}`)
  }

  function fill(input, value) {
    if (!(input instanceof HTMLInputElement)) throw Error('Remote field is not an input')
    input.value = value
    input.dispatchEvent(new Event('input', { bubbles: true }))
    input.dispatchEvent(new Event('change', { bubbles: true }))
  }

  async function listedRepositories() {
    const started = performance.now()
    while (performance.now() - started < uiTimeoutMilliseconds) {
      const entries = Array.from(document.querySelectorAll('[data-ui="remote-connect.directory-entry"][data-repository="true"]'))
      const names = entries.map(entry => entry.querySelector('span')?.textContent.trim())
      if (expectedNames.every(name => names.includes(name))) return entries
      const error = document.querySelector('[data-ui="remote-connect.directory-error"]')
      if (error) throw Error(`Remote directory UI failed: ${error.textContent.trim()}`)
      await pause()
    }
    throw Error('UI did not show both Git repositories')
  }

  async function selectedPath(expected) {
    const started = performance.now()
    while (performance.now() - started < uiTimeoutMilliseconds) {
      const input = await element('[data-ui="remote-connect.path"]')
      if (input.value === expected) return
      await pause()
    }
    throw Error(`UI selected the wrong repository: ${expected}`)
  }

  async function probe(host, user, port, path) {
    const request = { schemaVersion, host, user, port, path }
    const listing = await invoke('list_remote_directory', { request })
    if (listing?.path !== path || !Array.isArray(listing.entries)) throw Error('Remote directory IPC failed')
    const found = listing.entries.filter(entry => entry.isGitRepository === true).map(entry => entry.name)
    if (!expectedNames.every(name => found.includes(name))) throw Error('Remote directory IPC omitted a fixture')
    for (const name of expectedNames) {
      const repository = await invoke('list_remote_directory', { request: { ...request, path: `${path}/${name}` } })
      if (repository?.path !== `${path}/${name}`) {
        throw Error(`Remote directory IPC failed for ${name}`)
      }
    }
    const menu = await element('[data-ui="repo-source.group"] [data-ui="menu-button.trigger"]')
    menu.click()
    const remote = await element('[data-ui="repo-source.remote"]')
    remote.click()
    const manual = await element('[data-ui="remote-connect.manual-entry"]')
    manual.click()
    fill(await element('[data-ui="remote-connect.host"]'), host)
    fill(await element('[data-ui="remote-connect.user"]'), user)
    fill(await element('[data-ui="remote-connect.port"]'), String(port))
    const selected = []
    for (const name of expectedNames) {
      fill(await element('[data-ui="remote-connect.path"]'), `${path}/`)
      const entries = await listedRepositories()
      const entry = entries.find(candidate => candidate.querySelector('span')?.textContent.trim() === name)
      if (!entry) throw Error(`UI repository entry missing: ${name}`)
      entry.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
      entry.click()
      await selectedPath(`${path}/${name}`)
      selected.push(name)
    }
    return { kind: 'complete', listing, selected }
  }

  window.gitvaneFastProbe = {
    start(host, user, port, path) {
      if (state.kind !== 'idle') throw Error('Fast browser probe already started')
      state.kind = 'pending'
      probe(host, user, port, path).then(
        result => Object.assign(state, result),
        error => Object.assign(state, { kind: 'failed', error: String(error) }),
      )
      return { kind: state.kind }
    },
    status() { return { ...state } },
  }
  return { ready: true }
})()
