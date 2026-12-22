// Exercise the real Field desk parent in Apple's offscreen web view.
// No native message handler, user scripts or access to the child document.
import AppKit
import Darwin
import Foundation
import WebKit

private struct Failure: Error {
  let message: String
  init(_ message: String) { self.message = message }
}

// Read the single launch line from the private pipe. Never log the URL or
// include the WebKit error object, which can carry the fragment.
private func launchURL(_ pipe: Pipe) throws -> URL {
  let input = pipe.fileHandleForReading
  var source = pollfd(fd: input.fileDescriptor, events: Int16(POLLIN), revents: 0)
  let deadline = ProcessInfo.processInfo.systemUptime + 10
  var line = Data()
  while !line.contains(10) && line.count < 128 {
    let remaining = deadline - ProcessInfo.processInfo.systemUptime
    guard remaining > 0 else { throw Failure("Field desk did not announce a URL") }
    let count = poll(&source, 1, Int32(remaining * 1000))
    if count < 0 && errno == EINTR { continue }
    guard count > 0 else { throw Failure("Field desk did not announce a URL") }
    var chunk = [UInt8](repeating: 0, count: 128 - line.count)
    let length = Darwin.read(input.fileDescriptor, &chunk, chunk.count)
    if length < 0 && errno == EINTR { continue }
    guard length > 0 else { throw Failure("Missing Field desk launch line") }
    line.append(contentsOf: chunk.prefix(length))
  }
  guard line.last == 10,
    let url = URL(string: String(decoding: line.dropLast(), as: UTF8.self)),
    let port = url.port, (1...65535).contains(port),
    let key = url.fragment, key.utf8.count == 64, key.allSatisfy(\.isHexDigit),
    url.absoluteString == "http://127.0.0.1:\(port)/#\(key)"
  else {
    throw Failure("Unexpected Field desk launch address")
  }
  return url
}

// Run only in the main frame's isolated client world. Watch the trusted
// parent's controls and message directions, never the applet's globals.
private let checks = #"""
  const byId = id => document.getElementById(id);
  const click = id => byId(id).click();
  const status = () => byId("status").textContent;
  const log = () => Array.from(byId("log").children, row => row.textContent);
  const frames = () => document.querySelectorAll("iframe");
  const ready = ["↑shell.ready", "↓shell.init", "↑theme.get", "↓theme.get.result"];
  const storage = ["↑storage.get", "↓storage.get.result"];
  let stage = "initial connection";

  async function until(predicate) {
    if (predicate()) return;
    await new Promise((resolve, reject) => {
      const observer = new MutationObserver(() => {
        if (!predicate()) return;
        clearTimeout(deadline);
        observer.disconnect();
        resolve();
      });
      const deadline = setTimeout(() => { observer.disconnect(); reject(); }, 6000);
      observer.observe(document.body, { childList: true, subtree: true, attributes: true });
    });
  }

  async function connected(allowed, previous) {
    const expected = allowed ? ready.concat(storage) : ready;
    await until(() => status() === "Connected" && expected.every(item => log().includes(item)));
    const frame = frames()[0];
    if (location.hash || frames().length !== 1 || previous?.isConnected
        || !frame.hasAttribute("srcdoc") || frame.getAttribute("sandbox") !== "allow-scripts"
        || frame.referrerPolicy !== "no-referrer" || byId("storage").checked !== allowed) {
      throw new Error();
    }
    return frame;
  }

  try {
    const initial = await connected(true);
    stage = "live theme change";
    click("clear");
    click("clay");
    await until(() => log().includes("↓theme.changed"));
    if (!initial.isConnected || byId("clay").getAttribute("aria-pressed") !== "true") return stage;

    stage = "storage disabled";
    click("clear");
    click("storage");
    const temporary = await connected(false, initial);
    click("ink");
    await until(() => log().includes("↓theme.changed"));
    if (log().some(item => item.includes("storage."))) return stage;

    stage = "storage restored";
    click("clear");
    click("storage");
    await connected(true, temporary);

    stage = "close";
    click("toggle");
    await until(() => status() === "Closed" && frames().length === 0);
    stage = "stop";
    click("stop");
    click("quit");
    await until(() => status() === "Stopped" && frames().length === 0);
    return "passed";
  } catch {
    return stage;
  }
  """#

@MainActor
private final class Driver: NSObject, WKNavigationDelegate {
  private var outcome: String?

  func run(_ url: URL) throws {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
    let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 1200, height: 800), configuration: config)
    view.navigationDelegate = self
    defer { view.stopLoading() }
    view.load(URLRequest(url: url))
    let deadline = Date(timeIntervalSinceNow: 30)
    while outcome == nil && Date() < deadline {
      RunLoop.main.run(mode: .default, before: deadline)
    }
    guard outcome == "passed" else { throw Failure(outcome ?? "Web view timed out") }
  }

  func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
    view.callAsyncJavaScript(checks, arguments: [:], in: nil, in: .defaultClient) { result in
      self.outcome = (try? result.get() as? String) ?? "Parent script failed"
    }
  }

  func webView(_ view: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
    outcome = "Navigation failed"
  }

  func webView(
    _ view: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: Error
  ) {
    outcome = "Could not load the loopback parent"
  }

  func webViewWebContentProcessDidTerminate(_ view: WKWebView) {
    outcome = "Web content process terminated"
  }
}

@main
@MainActor
private struct NativeHost {
  static func main() {
    do {
      try test()
      print("WKWebView passed private hello, sandbox, storage, theme, remount, close and stop")
    } catch {
      let message = (error as? Failure)?.message ?? "Could not launch or read Field desk"
      FileHandle.standardError.write(Data("WKWebView smoke failed: \(message)\n".utf8))
      exit(EXIT_FAILURE)
    }
  }

  private static func test() throws {
    guard CommandLine.arguments.count == 2 else {
      throw Failure("Usage: NativeHost /path/to/kehto-host-shell")
    }
    guard NSApplication.shared.activationPolicy() == .prohibited else {
      throw Failure("Run as a standalone background executable")
    }
    let host = Process()
    let pipe = Pipe()
    let exited = DispatchSemaphore(value: 0)
    host.executableURL = URL(fileURLWithPath: CommandLine.arguments[1])
    host.arguments = ["--port", "0"]
    host.standardInput = FileHandle.nullDevice
    host.standardOutput = pipe
    host.standardError = FileHandle.nullDevice
    host.terminationHandler = { _ in exited.signal() }
    try host.run()
    defer {
      if host.isRunning {
        host.terminate()
        if exited.wait(timeout: .now() + 1) == .timedOut && host.isRunning {
          kill(host.processIdentifier, SIGKILL)
          _ = exited.wait(timeout: .now() + 1)
        }
      }
    }
    let driver = Driver()
    try driver.run(launchURL(pipe))
    guard exited.wait(timeout: .now() + 3) == .success, host.terminationStatus == 0 else {
      throw Failure("Stop did not cleanly exit the Rust process")
    }
  }
}
