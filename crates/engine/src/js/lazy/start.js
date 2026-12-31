(internal) => {
  const define = (o, all) => {
    for (const [name, d] of Object.entries(Object.getOwnPropertyDescriptors(all))) {
      Object.defineProperty(o, name, { ...d, enumerable: false });
    }
  };
  const tag = (o, name) => Object.defineProperty(o, Symbol.toStringTag, { value: name, configurable: true });

  define(Document.prototype, {
    createTreeWalker(root, what, filter) { return new TreeWalker(root, what, filter); },
    createNodeIterator(root, what, filter) { return new NodeIterator(root, what, filter); },
  });

  // Marks and measures.
  let entries = [];
  const add = (name, entryType, startTime, duration, detail) => {
    const e = { name: String(name), entryType, startTime, duration, detail: detail ?? null };
    e.toJSON = () => ({ name: e.name, entryType, startTime, duration, detail: e.detail });
    Object.defineProperty(e, "toJSON", { enumerable: false });
    entries.push(e);
    return e;
  };
  const at = (v, or) => {
    if (v === undefined) return or;
    if (typeof v === "number") return v;
    const m = entries.findLast((e) => e.entryType === "mark" && e.name === String(v));
    if (!m) throw internal.domError("SyntaxError", `The mark '${v}' does not exist.`);
    return m.startTime;
  };
  const performance = {
    now: internal.now,
    timeOrigin: internal.timeOrigin,
    mark(name, o = {}) { return add(name, "mark", o.startTime ?? internal.now(), 0, o.detail); },
    measure(name, from, to) {
      let detail;
      if (typeof from === "object" && from !== null) {
        let start = from.start;
        if (start === undefined && from.duration !== undefined) start = at(from.end, internal.now()) - from.duration;
        ({ detail } = from);
        to = from.end ?? (from.duration === undefined ? undefined : at(start, 0) + from.duration);
        from = start;
      }
      const start = at(from, 0);
      return add(name, "measure", start, at(to, internal.now()) - start, detail);
    },
    getEntries: () => entries.toSorted((a, b) => a.startTime - b.startTime),
    getEntriesByType: (t) => performance.getEntries().filter((e) => e.entryType === t),
    getEntriesByName: (n, t) => performance.getEntries().filter((e) => e.name === n && (t === undefined || e.entryType === t)),
    clearMarks(n) { entries = entries.filter((e) => e.entryType !== "mark" || (n !== undefined && e.name !== n)); },
    clearMeasures(n) { entries = entries.filter((e) => e.entryType !== "measure" || (n !== undefined && e.name !== n)); },
    clearResourceTimings() {},
    toJSON: () => ({ timeOrigin: internal.timeOrigin }),
  };
  tag(performance, "Performance");

  const clipboard = {
    async writeText(text) { internal.copyText(String(text)); },
    readText: () => internal.readClipboard(),
  };
  const { language, platform, touch } = internal;
  const navigator = {
    userAgent: `TinyBrowser/1.0 (${platform})`,
    appName: "TinyBrowser",
    appVersion: "1.0",
    product: "TinyBrowser",
    vendor: "",
    platform,
    language,
    languages: Object.freeze([...new Set([language, language.split("-")[0]])]),
    onLine: true,
    cookieEnabled: true,
    doNotTrack: null,
    hardwareConcurrency: internal.cores,
    maxTouchPoints: touch ? 5 : 0,
    pdfViewerEnabled: false,
    webdriver: false,
    clipboard,
    sendBeacon(url, body) {
      fetch(url, { method: "POST", body, keepalive: true }).catch(() => {});
      return true;
    },
  };
  tag(navigator, "Navigator");
  tag(clipboard, "Clipboard");
  const getter = (v) => ({ get: () => v, set: undefined, enumerable: true, configurable: true });
  Object.defineProperty(globalThis, "navigator", getter(Object.freeze(navigator)));
  Object.defineProperty(globalThis, "clientInformation", { ...getter(navigator), enumerable: false });
  Object.defineProperty(globalThis, "performance", { value: performance, writable: true, configurable: true, enumerable: true });

  define(globalThis, {
    reportError(e) { internal.report(e); },
  });
}
