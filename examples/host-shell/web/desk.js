import { mountNapplet } from './projection.js'

const byId = id => document.getElementById(id)
// Strip the launch fragment before creating a srcdoc whose base URI
// can inherit the parent URL. A reload in this same tab keeps its key.
const key = 'field-desk-session'
const storageKey = 'field-desk-storage'
const paletteKey = 'field-desk-palette'
const storage = byId('storage')
const palettes = byId('palettes')
const activity = byId('log')
const choices = Array.from(palettes.querySelectorAll('button'))
let secret = ''
let palette = 'pine'
let current
let queue = Promise.resolve()

function launch() {
  const previous = sessionStorage.getItem(key)
  const candidate = location.hash.slice(1) || previous || ''
  if (location.hash) history.replaceState(null, '', '/')
  // A fragment change must never switch the key of a live connection.
  if (secret) return
  if (!/^[0-9a-f]{64}$/.test(candidate)) return failed()
  secret = candidate
  const savedPalette = previous === secret && sessionStorage.getItem(paletteKey)
  palette = choices.find(button => button.id === savedPalette)?.id || 'pine'
  storage.checked = previous !== secret || sessionStorage.getItem(storageKey) !== 'false'
  sessionStorage.setItem(key, secret)
  open()
}

function rememberControls() {
  for (const button of choices) {
    button.setAttribute('aria-pressed', String(button.id === palette))
  }
  sessionStorage.setItem(storageKey, String(storage.checked))
  sessionStorage.setItem(paletteKey, palette)
}

async function call(command, keepalive = false) {
  const response = await fetch('/call', {
    method: 'POST',
    mode: 'same-origin',
    credentials: 'omit',
    referrerPolicy: 'same-origin',
    keepalive,
    headers: { 'Content-Type': 'application/json', 'X-Kehto-Session': secret },
    body: JSON.stringify(command)
  })
  if (!response.ok) throw new Error('Host rejected the command')
  return response.json()
}

function updateStatus(text, live = false) {
  const status = byId('status')
  status.textContent = text
  status.toggleAttribute('data-live', live)
  for (const control of [storage, palettes, byId('reload'), byId('toggle')]) {
    control.disabled = !live
  }
}

function showNotice(title, detail, canOpen) {
  byId('empty').hidden = false
  byId('notice').textContent = title
  byId('detail').textContent = detail
  byId('open').hidden = !canOpen
}

function detach() {
  const old = current
  current = undefined
  old?.frame?.destroy()
  return old
}

function failed() {
  const old = detach()
  if (old) retire(old)
  secret = ''
  byId('stop').disabled = true
  updateStatus('Disconnected')
  showNotice('Cannot reach the host', 'Use the full URL printed by the Rust process.', false)
}

// Serialize host calls. A storage write reaches Rust before a later reload.
// The projection provides its own bounded queue during the hello handshake.
function enqueue(task) {
  const result = queue.then(task)
  queue = result.catch(failed)
  return result
}

function record(type, fromHost) {
  const row = document.createElement('li')
  const direction = document.createElement('b')
  direction.textContent = fromHost ? '↓' : '↑'
  direction.classList.toggle('down', fromHost)
  direction.setAttribute('aria-label', fromHost ? 'To applet' : 'To host')
  const label = document.createElement('span')
  label.textContent = type
  row.append(direction, label)
  byId('quiet').hidden = true
  byId('clear').disabled = false
  activity.prepend(row)
  if (activity.childElementCount > 6) activity.lastElementChild.remove()
}

function deliver(target, replies) {
  if (current !== target) return
  for (const message of replies) {
    if (target.frame.send(message)) record(message.type, true)
  }
}

function retire(target) {
  // A replaced registration is already dead. This best-effort close also
  // covers browser teardown, where a network reply may never arrive.
  return call({ op: 'close', window: target.id }, true).catch(() => undefined)
}

function open() {
  rememberControls()
  updateStatus('Opening')
  byId('open').hidden = true
  enqueue(async () => {
    detach()
    const doc = await call({ op: 'open', storage: storage.checked, palette })
    byId('session').textContent = 'Window ' + doc.window + ' · 127.0.0.1'
    byId('digest').textContent = doc.hash
    byId('event').textContent = JSON.stringify(doc.manifest, null, 2)
    byId('verify').hidden = false
    byId('empty').hidden = true
    byId('stop').disabled = false
    byId('hint').textContent = storage.checked
      ? 'Keep the list in Rust memory across reloads. Changing access reopens the applet.'
      : 'Edits stay in this window. Turn storage on to restore your saved list.'
    const target = { id: doc.window }
    current = target
    target.frame = mountNapplet(byId('mount'), doc.srcdoc, {
      onHello: () => enqueue(async () => {
        if (current !== target) return false
        await call({ op: 'hello', window: target.id })
        if (current !== target) return false
        updateStatus('Connected', true)
        return true
      }),
      onMessage: message => enqueue(async () => {
        if (current !== target) return
        record(message.type, false)
        const replies = await call({ op: 'message', window: target.id, message })
        deliver(target, replies)
      }),
      onClose: () => {
        if (current !== target) return
        current = undefined
        retire(target)
        updateStatus('Closed')
        showNotice('Applet closed', 'The shell retired this window and its grants.', true)
      }
    })
    target.frame.iframe.title = 'Trail kit'
  })
}

palettes.addEventListener('click', event => {
  const button = event.target.closest('button')
  if (!button || button.id === palette || !current) return
  palette = button.id
  rememberControls()
  const target = current
  enqueue(async () => {
    if (current !== target) return
    const replies = await call({ op: 'theme', window: target.id, palette: button.id })
    deliver(target, replies)
  })
})

byId('clear').onclick = () => {
  activity.replaceChildren()
  byId('clear').disabled = true
  byId('quiet').hidden = false
}
byId('verify').onclick = () => byId('manifest').showModal()
byId('done').onclick = () => byId('manifest').close()
byId('stop').onclick = () => byId('confirm').showModal()
byId('cancel').onclick = () => byId('confirm').close()
byId('quit').onclick = () => {
  byId('confirm').close()
  updateStatus('Stopping')
  byId('stop').disabled = true
  enqueue(async () => {
    detach()
    await call({ op: 'stop' })
    secret = ''
    sessionStorage.removeItem(key)
    sessionStorage.removeItem(storageKey)
    sessionStorage.removeItem(paletteKey)
    updateStatus('Stopped')
    showNotice('Host stopped', 'Run the example again to start a new session.', false)
  })
}
byId('toggle').onclick = () => enqueue(() => current?.frame.destroy())
byId('reload').onclick = open
byId('open').onclick = open
storage.onchange = open
window.addEventListener('pageshow', event => { if (event.persisted && secret) open() })
// Pasting a complete launch URL over the bare URL in this tab changes only its fragment.
window.addEventListener('hashchange', launch)
launch()
