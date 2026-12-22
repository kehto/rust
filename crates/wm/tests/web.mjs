// Rebuild the fixture with Node 22.6+ and the pinned kehto/web checkout.
// The web package ships its TypeScript entry directly.
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const source = pathToFileURL(resolve(process.argv[2], 'packages/wm/src/index.ts'))
const { createWmService } = await import(source)
const notifications = []
const hooks = {
  onWindowCreated: (...args) => notifications.push(['create', ...args]),
  onWindowDestroyed: (...args) => notifications.push(['close', ...args]),
  onWindowMoved: (...args) => notifications.push(['move', ...args]),
  selectLayout: (...args) => notifications.push(['select', ...args])
}
const strategy = {
  arrange() {
    throw new Error('The host owns the layout pass')
  }
}
const wm = createWmService({ hooks, strategy })
const snapshots = []
const record = () => snapshots.push([wm.state.get(), wm.workspace.list()])
const notes = { title: 'Notes', class: 'editor' }

record()
const first = wm.window.create(notes)
const second = wm.window.create({ ...notes, iframeSrc: 'about:blank' })
wm.window.focus(first)
wm.window.move(second, 'mail')
wm.window.move('missing', 'mail')
record()
wm.workspace.switch('mail')
wm.window.close(second)
wm.window.close(second)
record()
wm.window.close(first)
record()
wm.window.focus('external')
wm.workspace.switch(3.5)
wm.window.create(notes)
record()
wm.destroy()
record()
wm.window.create(notes)
record()

console.log(JSON.stringify({ notifications, snapshots }, null, 2))
