// Bundle these static assets together. Only the trusted parent imports them.
import init, { Processor, projection, service } from "./kehto_flow_web.js";

async function load(source) {
  const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  try {
    return await import(url);
  } finally {
    URL.revokeObjectURL(url);
  }
}

await init();
const { mountNapplet } = await load(projection());
const { createFlowService } = await load(service());

/**
 * Register explicitly selected local processors. The caller approves each
 * verified publication and provides its original bytes. Keep the returned
 * service and mount handles in the trusted parent.
 */
export function createHost(options) {
  const flow = createFlowService(options);

  function mount(windowId, container, manifest, bytes) {
    const gate = new Processor(JSON.stringify(manifest), bytes);
    let retired = false;
    let resolve;
    const ready = new Promise(done => { resolve = done; });
    function retire() {
      if (retired) return;
      retired = true;
      resolve(false);
      gate.revoke();
      gate.free();
    }
    try {
      const binding = flow.bind(windowId, gate);
      const frame = mountNapplet(container, gate.document(), {
        flow: {
          ...binding,
          connect(send) {
            binding.connect(send);
            resolve(true);
          },
        },
        onHello: () => gate.hello(),
        onMessage() {
          // This isolated example grants no other domain.
        },
        onClose: retire,
      });
      function revoke() {
        if (retired) return;
        for (const id of gate.revoke()) binding.withdraw(id);
        frame.destroy();
      }
      return { frame, ready, revoke };
    } catch (error) {
      retire();
      throw error;
    }
  }

  return { flow, mount };
}
