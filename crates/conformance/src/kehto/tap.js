// Playwright installs this observer in the probe realm before the bootstrap.
(() => {
  const receive = MessagePort.prototype.addEventListener
  const post = MessagePort.prototype.postMessage
  const taps = new WeakMap()
  const traffic = []
  MessagePort.prototype.addEventListener = function (type, ...args) {
    if (type === 'message') taps.set(this, (taps.get(this) ?? 0) + 1)
    return receive.call(this, type, ...args)
  }
  MessagePort.prototype.postMessage = function (data, ...args) {
    traffic.push({ type: data?.type, receivers: taps.get(this) ?? 0 })
    return post.call(this, data, ...args)
  }
  Object.defineProperty(window, 'kehtoTraffic', { value: () => structuredClone(traffic) })
})()
