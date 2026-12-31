(internal) => {
  class MessagePort extends EventTarget {
    #other = null;
    #started = false;
    #waiting = [];

    static join(a, b) {
      a.#other = b;
      b.#other = a;
    }
    #deliver(data) { this.dispatchEvent(new MessageEvent("message", { data })); }
    postMessage(data) {
      const to = this.#other;
      if (!to) return;
      const copy = structuredClone(data);
      if (to.#started) internal.post(() => to.#deliver(copy));
      else to.#waiting.push(copy);
    }
    start() {
      if (this.#started) return;
      this.#started = true;
      for (const data of this.#waiting.splice(0)) internal.post(() => this.#deliver(data));
    }
    close() {
      if (this.#other) this.#other.#other = null;
      this.#other = null;
    }
  }
  const { join } = MessagePort;
  delete MessagePort.join;
  internal.handlers(MessagePort.prototype, "message messageerror");
  // Setting the function for messages starts the port as well.
  const own = Object.getOwnPropertyDescriptor(MessagePort.prototype, "onmessage");
  Object.defineProperty(MessagePort.prototype, "onmessage", {
    get() { return own.get.call(this); },
    set(f) {
      own.set.call(this, f);
      this.start();
    },
    configurable: true,
    enumerable: true,
  });

  class MessageChannel {
    constructor() {
      this.port1 = new MessagePort();
      this.port2 = new MessagePort();
      join(this.port1, this.port2);
    }
  }

  const channels = new Set();
  class BroadcastChannel extends EventTarget {
    #name;
    constructor(name) {
      super();
      this.#name = String(name);
      channels.add(this);
    }
    get name() { return this.#name; }
    postMessage(data) {
      const copy = structuredClone(data);
      for (const c of channels) {
        if (c === this || c.#name !== this.#name) continue;
        internal.post(() => channels.has(c) && c.dispatchEvent(new MessageEvent("message", { data: copy, origin })));
      }
    }
    close() { channels.delete(this); }
  }
  internal.handlers(BroadcastChannel.prototype, "message messageerror");

  const postMessage = (data) => {
    const copy = structuredClone(data);
    internal.post(() => window.dispatchEvent(new MessageEvent("message", { data: copy, origin, source: window })));
  };

  const requestIdleCallback = (f) => setTimeout(() => {
    const end = internal.now() + 12;
    f({ didTimeout: false, timeRemaining: () => Math.max(0, end - internal.now()) });
  }, 1);
  const cancelIdleCallback = (id) => clearTimeout(id);

  class DataTransfer {
    #data = new Map();
    dropEffect = "none";
    effectAllowed = "all";
    files = [];
    get types() { return [...this.#data.keys(), ...(this.files.length ? ["Files"] : [])]; }
    get items() {
      const texts = [...this.#data].map(([type, text]) => ({ kind: "string", type, getAsString: (f) => f(text), getAsFile: () => null }));
      const files = Array.from(this.files, (f) => ({ kind: "file", type: f.type, getAsFile: () => f, getAsString() {} }));
      return [...texts, ...files];
    }
    #name(type) {
      type = String(type).toLowerCase();
      return type === "text" ? "text/plain" : type === "url" ? "text/uri-list" : type;
    }
    getData(type) { return this.#data.get(this.#name(type)) ?? ""; }
    setData(type, text) { this.#data.set(this.#name(type), String(text)); }
    clearData(type) {
      if (type === undefined) this.#data.clear();
      else this.#data.delete(this.#name(type));
    }
    setDragImage() {}
  }

  class PerformanceObserver {
    static supportedEntryTypes = [];
    observe() {}
    disconnect() {}
    takeRecords() { return []; }
  }

  class Touch {
    constructor(init) { Object.assign(this, { radiusX: 1, radiusY: 1, rotationAngle: 0, force: 1 }, init); }
  }
  return {
    MessageChannel, MessagePort, BroadcastChannel, postMessage, requestIdleCallback, cancelIdleCallback, DataTransfer,
    PerformanceObserver, Touch,
  };
}
