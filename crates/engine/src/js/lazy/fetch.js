(internal) => {
  const encoder = internal.encode;
  const decode = (bytes) => {
    const text = internal.decode(bytes, "utf-8", false, false)[0];
    return text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;
  };
  const view = (v) => (ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : new Uint8Array(v));
  const tag = (c, name) => Object.defineProperty(c.prototype, Symbol.toStringTag, { value: name, configurable: true });

  // ---- files ----------------------------------------------------------------------------

  let bytesOf;
  class Blob {
    #bytes;
    #type;
    constructor(parts = [], { type = "", endings } = {}) {
      if (typeof parts !== "object" || parts === null || !parts[Symbol.iterator]) {
        throw new TypeError("Failed to construct 'Blob': The provided value cannot be converted to a sequence.");
      }
      const all = [];
      for (const p of parts) {
        if (p instanceof Blob) all.push(p.#bytes);
        else if (p instanceof ArrayBuffer || ArrayBuffer.isView(p)) all.push(view(p));
        else all.push(encoder(endings === "native" ? String(p).replaceAll("\r\n", "\n") : String(p)));
      }
      this.#bytes = internal.concat(all);
      type = String(type);
      this.#type = /^[\x20-\x7e]*$/.test(type) ? type.toLowerCase() : "";
    }
    static { bytesOf = (b) => b.#bytes; }
    get size() { return this.#bytes.length; }
    get type() { return this.#type; }
    slice(from = 0, to = this.size, type = "") { return new Blob([this.#bytes.slice(from, to)], { type }); }
    async text() { return internal.decode(this.#bytes, "utf-8", false, false)[0]; }
    async arrayBuffer() { return this.#bytes.slice().buffer; }
    async bytes() { return this.#bytes.slice(); }
    stream() { return streamOf(this.#bytes); }
  }

  class File extends Blob {
    #name;
    #modified;
    constructor(parts, name, options = {}) {
      super(parts, options);
      this.#name = String(name);
      this.#modified = Number(options.lastModified ?? Date.now());
    }
    get name() { return this.#name; }
    get lastModified() { return this.#modified; }
    get lastModifiedDate() { return new Date(this.#modified); }
    get webkitRelativePath() { return ""; }
  }

  class FileReader extends EventTarget {
    readyState = 0;
    result = null;
    error = null;
    #turn = 0;
    #read(blob, f) {
      if (!(blob instanceof Blob)) throw new TypeError("parameter 1 is not of type 'Blob'.");
      if (this.readyState === 1) throw internal.domError("InvalidStateError", "The object is already busy reading Blobs.");
      this.readyState = 1;
      this.result = null;
      const turn = ++this.#turn;
      internal.post(() => {
        if (turn !== this.#turn) return;
        const total = { lengthComputable: true, loaded: blob.size, total: blob.size };
        this.dispatchEvent(new ProgressEvent("loadstart", total));
        this.result = f(bytesOf(blob));
        this.readyState = 2;
        for (const kind of ["progress", "load", "loadend"]) this.dispatchEvent(new ProgressEvent(kind, total));
      });
    }
    readAsText(blob, encoding = "utf-8") { this.#read(blob, (b) => new TextDecoder(encoding).decode(b)); }
    readAsArrayBuffer(blob) { this.#read(blob, (b) => b.slice().buffer); }
    readAsDataURL(blob) {
      this.#read(blob, (b) => `data:${blob.type || "application/octet-stream"};base64,${internal.bytesToBase64(b)}`);
    }
    readAsBinaryString(blob) { this.#read(blob, (b) => internal.decode(b, "latin1", false, false)[0]); }
    abort() {
      if (this.readyState !== 1) return;
      this.#turn++;
      this.readyState = 2;
      this.result = null;
      for (const kind of ["abort", "loadend"]) this.dispatchEvent(new ProgressEvent(kind));
    }
  }
  Object.assign(FileReader, { EMPTY: 0, LOADING: 1, DONE: 2 });
  internal.handlers(FileReader.prototype, "loadstart progress load abort error loadend");

  class FormData {
    #list = [];
    constructor(form, submitter) {
      if (form !== undefined) {
        this.#list = internal.formEntries(form, submitter ?? null).map(([k, v]) => [k, typeof v === "string" ? v : new File([v.bytes], v.name, v)]);
        form.dispatchEvent(new FormDataEvent("formdata", { bubbles: true, formData: this }));
      }
    }
    #value(v, name) {
      if (!(v instanceof Blob)) return String(v);
      if (v instanceof File && name === undefined) return v;
      return new File([v], name ?? v.name ?? "blob", { type: v.type });
    }
    append(k, v, name) { this.#list.push([String(k), this.#value(v, name)]); }
    set(k, v, name) {
      k = String(k);
      const first = this.#list.find((e) => e[0] === k);
      if (!first) return this.append(k, v, name);
      first[1] = this.#value(v, name);
      this.#list = this.#list.filter((e) => e === first || e[0] !== k);
    }
    delete(k) { this.#list = this.#list.filter((e) => e[0] !== String(k)); }
    get(k) { return this.#list.find((e) => e[0] === String(k))?.[1] ?? null; }
    getAll(k) { return this.#list.filter((e) => e[0] === String(k)).map((e) => e[1]); }
    has(k) { return this.#list.some((e) => e[0] === String(k)); }
    forEach(f, self) { for (const [k, v] of this.#list) f.call(self, v, k, this); }
    *entries() { for (const [k, v] of this.#list) yield [k, v]; }
    *keys() { for (const e of this.#list) yield e[0]; }
    *values() { for (const e of this.#list) yield e[1]; }
    [Symbol.iterator]() { return this.entries(); }
  }

  // ---- streams --------------------------------------------------------------------------

  /** Without strategies and transfers, but enough to read what arrives piece by piece. */
  class ReadableStream {
    #queue = [];
    #waiting = [];
    #state = "open";
    #error;
    #source;
    #reader = null;
    #controller;
    #pulling = false;

    constructor(source = {}) {
      this.#source = source;
      const s = this;
      this.#controller = {
        enqueue(chunk) {
          if (s.#state !== "open") throw new TypeError("The stream is not in a state that permits enqueue");
          const w = s.#waiting.shift();
          if (w) w.resolve({ value: chunk, done: false });
          else s.#queue.push(chunk);
        },
        close() {
          if (s.#state !== "open") return;
          s.#state = "closed";
          if (!s.#queue.length) for (const w of s.#waiting.splice(0)) w.resolve({ value: undefined, done: true });
        },
        error(e) {
          if (s.#state !== "open") return;
          [s.#state, s.#error, s.#queue] = ["failed", e, []];
          for (const w of s.#waiting.splice(0)) w.reject(e);
        },
        get desiredSize() { return s.#state === "open" ? 1 - s.#queue.length : 0; },
      };
      const started = source.start?.(this.#controller);
      if (started instanceof Promise) started.catch((e) => this.#controller.error(e));
    }
    get locked() { return this.#reader !== null; }

    #read() {
      if (this.#queue.length) return Promise.resolve({ value: this.#queue.shift(), done: false });
      if (this.#state === "failed") return Promise.reject(this.#error);
      if (this.#state === "closed") return Promise.resolve({ value: undefined, done: true });
      const w = Promise.withResolvers();
      this.#waiting.push(w);
      this.#pull();
      return w.promise;
    }
    async #pull() {
      if (this.#pulling || !this.#source.pull) return;
      this.#pulling = true;
      try {
        while (this.#waiting.length && this.#state === "open") await this.#source.pull(this.#controller);
      } catch (e) {
        this.#controller.error(e);
      }
      this.#pulling = false;
    }
    async #cancel(reason) {
      if (this.#state === "open") {
        this.#queue = [];
        this.#controller.close();
        await this.#source.cancel?.(reason);
      }
    }
    getReader() {
      if (this.#reader) throw new TypeError("ReadableStream is locked to a reader");
      const s = this;
      const check = (r) => { if (s.#reader !== r) throw new TypeError("This reader has been released"); };
      this.#reader = {
        async read() {
          check(this);
          return s.#read();
        },
        async cancel(reason) {
          check(this);
          return s.#cancel(reason);
        },
        releaseLock() { if (s.#reader === this) s.#reader = null; },
      };
      return this.#reader;
    }
    cancel(reason) { return this.#cancel(reason); }
    async *values() {
      const reader = this.getReader();
      try {
        for (;;) {
          const { value, done } = await reader.read();
          if (done) return;
          yield value;
        }
      } finally {
        await reader.cancel();
        reader.releaseLock();
      }
    }
    [Symbol.asyncIterator]() { return this.values(); }
    tee() {
      const reader = this.getReader();
      const sides = [];
      const pull = async () => {
        const { value, done } = await reader.read();
        for (const c of sides) done ? c.close() : c.enqueue(value);
      };
      const make = () => new ReadableStream({ start(c) { sides.push(c); }, pull });
      return [make(), make()];
    }
    pipeThrough({ writable, readable }) {
      this.pipeTo(writable);
      return readable;
    }
    async pipeTo(to) {
      const writer = to.getWriter();
      for await (const chunk of this) await writer.write(chunk);
      await writer.close();
    }
    static from(list) {
      const i = (list[Symbol.asyncIterator] ?? list[Symbol.iterator]).call(list);
      return new ReadableStream({
        async pull(c) {
          const { value, done } = await i.next();
          done ? c.close() : c.enqueue(value);
        },
      });
    }
  }
  const streamOf = (bytes) => new ReadableStream({
    start(c) {
      if (bytes.length) c.enqueue(bytes);
      c.close();
    },
  });

  // ---- requests -----------------------------------------------------------------------------

  const TOKEN = /^[!#$%&'*+\-.^_`|~0-9a-z]+$/;
  class Headers {
    #map = new Map();
    constructor(init) {
      if (init === undefined || init === null) return;
      if (typeof init !== "object") throw new TypeError("Failed to construct 'Headers': The provided value is not of type 'HeadersInit'.");
      if (init instanceof Headers) for (const [k, v] of init.#map) this.#map.set(k, v);
      else if (typeof init[Symbol.iterator] === "function") for (const [k, v] of init) this.append(k, v);
      else for (const k of Object.keys(init)) this.append(k, init[k]);
    }
    #name(k) {
      k = String(k).toLowerCase();
      if (!TOKEN.test(k)) throw new TypeError(`Invalid header name: '${k}'`);
      return k;
    }
    append(k, v) {
      k = this.#name(k);
      v = String(v).trim();
      this.#map.set(k, this.#map.has(k) ? `${this.#map.get(k)}, ${v}` : v);
    }
    set(k, v) { this.#map.set(this.#name(k), String(v).trim()); }
    get(k) { return this.#map.get(this.#name(k)) ?? null; }
    has(k) { return this.#map.has(this.#name(k)); }
    delete(k) { this.#map.delete(this.#name(k)); }
    getSetCookie() { return this.has("set-cookie") ? [this.get("set-cookie")] : []; }
    forEach(f, self) { for (const [k, v] of this) f.call(self, v, k, this); }
    *entries() { yield* [...this.#map].sort((a, b) => (a[0] < b[0] ? -1 : 1)); }
    *keys() { for (const [k] of this) yield k; }
    *values() { for (const [, v] of this) yield v; }
    [Symbol.iterator]() { return this.entries(); }
  }

  /** The bytes and the type of a body. */
  const readBody = (v) => {
    if (typeof v === "string") return [encoder(v), "text/plain;charset=UTF-8"];
    if (v instanceof URLSearchParams) return [encoder(v.toString()), "application/x-www-form-urlencoded;charset=UTF-8"];
    if (v instanceof Blob) return [bytesOf(v), v.type || null];
    if (v instanceof ArrayBuffer || ArrayBuffer.isView(v)) return [view(v).slice(), null];
    if (v instanceof FormData) {
      const mark = `----TinyBrowser${crypto.randomUUID().replaceAll("-", "")}`;
      const name = (s) => s.replaceAll("\r\n", "%0D%0A").replaceAll("\n", "%0A").replaceAll('"', "%22");
      const parts = [];
      for (const [k, e] of v) {
        const head = `--${mark}\r\nContent-Disposition: form-data; name="${name(k)}"`;
        if (typeof e === "string") {
          parts.push(encoder(`${head}\r\n\r\n${e.replace(/\r?\n/g, "\r\n")}\r\n`));
        } else {
          parts.push(encoder(`${head}; filename="${name(e.name)}"\r\nContent-Type: ${e.type || "application/octet-stream"}\r\n\r\n`));
          parts.push(bytesOf(e), encoder("\r\n"));
        }
      }
      parts.push(encoder(`--${mark}--\r\n`));
      return [internal.concat(parts), `multipart/form-data; boundary=${mark}`];
    }
    return [encoder(String(v)), "text/plain;charset=UTF-8"];
  };

  const parseForm = (bytes, type) => {
    const form = new FormData();
    const mark = /boundary="?([^";]+)"?/i.exec(type)?.[1];
    if (!mark) {
      for (const [k, v] of new URLSearchParams(decode(bytes))) form.append(k, v);
      return form;
    }
    // One character for each byte.
    const text = internal.decode(bytes, "latin1", false, false)[0];
    for (const part of text.split(`--${mark}`).slice(1, -1)) {
      const at = part.indexOf("\r\n\r\n");
      const [head, body] = [part.slice(2, at), part.slice(at + 4, -2)];
      const raw = Uint8Array.from(body, (c) => c.charCodeAt(0));
      const get = (n) => new RegExp(`[; ]${n}="([^"]*)"`, "i").exec(head)?.[1];
      const file = get("filename");
      const kind = /content-type:\s*([^\r\n]+)/i.exec(head)?.[1] ?? "";
      if (file === undefined) form.append(get("name") ?? "", decode(raw));
      else form.append(get("name") ?? "", new File([raw], file, { type: kind }));
    }
    return form;
  };

  /** What requests and responses have in common. */
  class Body {
    /** Bytes, a promise for them, a stream, or null. */
    #body = null;
    #used = false;
    #stream = null;

    constructor(body) { this.#body = body; }
    static bodyOf(b) { return b.#body; }
    get bodyUsed() { return this.#used || !!this.#stream?.locked; }
    get body() {
      if (this.#body === null) return null;
      if (!this.#stream) {
        const b = this.#body;
        this.#stream = b instanceof ReadableStream ? b : b instanceof Uint8Array ? streamOf(b) : b.stream();
      }
      return this.#stream;
    }
    async #all() {
      if (this.bodyUsed) throw new TypeError("body stream already read");
      const b = this.#body;
      if (b === null) return new Uint8Array();
      this.#used = true;
      if (b instanceof Uint8Array) return b;
      if (this.#stream || b instanceof ReadableStream) {
        const parts = [];
        for await (const chunk of this.#stream ?? b) parts.push(typeof chunk === "string" ? encoder(chunk) : view(chunk));
        return internal.concat(parts);
      }
      return b.all();
    }
    async text() { return decode(await this.#all()); }
    async json() { return JSON.parse(decode(await this.#all())); }
    async bytes() { return (await this.#all()).slice(); }
    async arrayBuffer() {
      const b = await this.#all();
      return b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer;
    }
    async blob() { return new Blob([await this.#all()], { type: this.headers.get("content-type") ?? "" }); }
    async formData() { return parseForm(await this.#all(), this.headers.get("content-type") ?? ""); }
    /** The body for a copy of this object. */
    static split(b) {
      if (b.bodyUsed) throw new TypeError("body is already used");
      if (b.#body instanceof ReadableStream || b.#stream) {
        const [one, two] = b.body.tee();
        [b.#body, b.#stream] = [one, one];
        return two;
      }
      return b.#body;
    }
  }
  const { bodyOf, split } = Body;
  delete Body.bodyOf;
  delete Body.split;

  class Request extends Body {
    #method;
    #url;
    #headers;
    #signal;
    #options;
    constructor(input, init = {}) {
      const from = input instanceof Request ? input : null;
      let body = from ? bodyOf(from) : null;
      const headers = new Headers(init.headers ?? from?.headers);
      const method = String(init.method ?? from?.method ?? "GET");
      const known = method.toUpperCase();
      const name = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT", "PATCH"].includes(known) ? known : method;
      if (init.body !== undefined && init.body !== null) {
        if (name === "GET" || name === "HEAD") throw new TypeError("Request with GET/HEAD method cannot have body.");
        const [bytes, type] = readBody(init.body);
        body = bytes;
        if (type && !headers.has("content-type")) headers.set("content-type", type);
      }
      super(body);
      const url = from ? from.url : internal.parseUrl(String(input), document.baseURI)?.[0];
      if (!url) throw new TypeError(`Failed to parse URL from ${input}`);
      this.#method = name;
      this.#url = url;
      this.#headers = headers;
      this.#signal = init.signal ?? from?.signal ?? null;
      this.#options = init;
    }
    get method() { return this.#method; }
    get url() { return this.#url; }
    get headers() { return this.#headers; }
    get signal() { return this.#signal ?? new AbortController().signal; }
    get mode() { return this.#options.mode ?? "cors"; }
    get credentials() { return this.#options.credentials ?? "same-origin"; }
    get cache() { return this.#options.cache ?? "default"; }
    get redirect() { return this.#options.redirect ?? "follow"; }
    get referrer() { return ""; }
    get integrity() { return this.#options.integrity ?? ""; }
    get keepalive() { return !!this.#options.keepalive; }
    clone() { return new Request(this); }
  }

  const internals = Symbol("internals");
  class Response extends Body {
    #status;
    #statusText;
    #headers;
    #url = "";
    #type = "default";
    #redirected = false;
    constructor(body = null, init = {}) {
      const own = init[internals];
      const headers = new Headers(init.headers);
      if (!own && body !== null) {
        if (body instanceof ReadableStream) {
          // Is read piece by piece.
        } else {
          const [bytes, type] = readBody(body);
          body = bytes;
          if (type && !headers.has("content-type")) headers.set("content-type", type);
        }
      }
      super(body);
      const status = init.status ?? 200;
      if (!own && (status < 200 || status > 599)) {
        throw new RangeError(`The status provided (${status}) is outside the range [200, 599].`);
      }
      this.#status = status;
      this.#statusText = String(init.statusText ?? "");
      this.#headers = headers;
      if (own) [this.#url, this.#type, this.#redirected] = own;
    }
    get status() { return this.#status; }
    get statusText() { return this.#statusText; }
    get ok() { return this.#status >= 200 && this.#status < 300; }
    get headers() { return this.#headers; }
    get url() { return this.#url; }
    get type() { return this.#type; }
    get redirected() { return this.#redirected; }
    clone() {
      const own = [this.#url, this.#type, this.#redirected];
      const { status, statusText, headers } = this;
      return new Response(split(this), { status, statusText, headers, [internals]: own });
    }
    static json(data, init = {}) {
      const headers = new Headers(init.headers);
      if (!headers.has("content-type")) headers.set("content-type", "application/json");
      return new Response(JSON.stringify(data), { ...init, headers });
    }
    static error() { return new Response(null, { status: 0, [internals]: ["", "error", false] }); }
    static redirect(url, status = 302) {
      return new Response(null, { status, headers: { location: internal.parseUrl(String(url), document.baseURI)[0] } });
    }
  }

  /** The body of a response as it arrives. */
  class Arriving {
    #parts = [];
    #done = Promise.withResolvers();
    #controller = null;
    #end = null;
    constructor(stop) {
      this.stop = stop;
      this.#done.promise.catch(() => {});
    }
    data(bytes) {
      if (this.#controller) this.#controller.enqueue(bytes);
      else this.#parts.push(bytes);
    }
    finish(error) {
      this.#end = { error };
      if (error) {
        this.#controller?.error(error);
        this.#done.reject(error);
      } else {
        this.#controller?.close();
        this.#done.resolve();
      }
    }
    async all() {
      await this.#done.promise;
      const all = this.#parts;
      this.#parts = [];
      return all.length === 1 ? all[0] : internal.concat(all);
    }
    stream() {
      return new ReadableStream({
        start: (c) => {
          for (const p of this.#parts.splice(0)) c.enqueue(p);
          if (this.#end?.error) c.error(this.#end.error);
          else if (this.#end) c.close();
          else this.#controller = c;
        },
        cancel: () => this.stop(),
      });
    }
  }

  /** Sends a request. `on` has functions for what comes back. */
  const send = (method, url, headers, body, follow, on) => {
    const flat = [];
    for (const [k, v] of headers) flat.push(k, v);
    return internal.fetch(method, url, flat, body, follow, (kind, ...v) => on[kind](...v));
  };

  const fetch = (input, init) => new Promise((resolve, reject) => {
    const r = new Request(input, init);
    const signal = init?.signal ?? (input instanceof Request ? input.signal : null);
    if (signal?.aborted) throw signal.reason;
    let body = bodyOf(r);
    if (body !== null && !(body instanceof Uint8Array)) throw new TypeError("Streams cannot be sent as a body");
    let arriving = null;
    let id = 0;
    const stop = () => {
      internal.stopFetch(id);
      const e = signal?.reason ?? internal.domError("AbortError", "The user aborted a request.");
      arriving?.finish(e);
      reject(e);
    };
    const done = () => signal?.removeEventListener("abort", stop);
    signal?.addEventListener("abort", stop);
    id = send(r.method, r.url, r.headers, body, r.redirect === "follow", {
      head(status, statusText, flat, url) {
        const headers = [];
        for (let i = 0; i < flat.length; i += 2) if (TOKEN.test(flat[i].toLowerCase())) headers.push([flat[i], flat[i + 1]]);
        const type = status >= 300 && status < 400 && r.redirect === "manual" ? "opaqueredirect" : "basic";
        const empty = status === 204 || status === 304 || r.method === "HEAD";
        arriving = new Arriving(() => internal.stopFetch(id));
        resolve(new Response(empty ? null : arriving, { status, statusText, headers, [internals]: [url, type, url !== r.url] }));
      },
      data(bytes) { arriving?.data(bytes); },
      end() {
        done();
        arriving?.finish();
      },
      fail(why) {
        done();
        const e = new TypeError(`Failed to fetch ${r.url}: ${why}`);
        arriving?.finish(e);
        reject(e);
      },
    });
  });

  // ---- the old way ------------------------------------------------------------------------------

  class XMLHttpRequestEventTarget extends EventTarget {}
  internal.handlers(XMLHttpRequestEventTarget.prototype, "loadstart progress abort error load timeout loadend");

  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    readyState = 0;
    status = 0;
    statusText = "";
    responseURL = "";
    responseType = "";
    timeout = 0;
    withCredentials = false;
    upload = new XMLHttpRequestEventTarget();
    #method;
    #url;
    #headers;
    #answer = [];
    #bytes = null;
    #parts = [];
    #kind = null;
    #id = 0;
    #timer = 0;
    #value = undefined;

    open(method, url, isAsync = true) {
      if (!isAsync) throw internal.domError("NotSupportedError", "Requests that block are not supported");
      this.#stop();
      this.#method = String(method).toUpperCase();
      this.#url = internal.parseUrl(String(url), document.baseURI)?.[0];
      if (!this.#url) throw internal.domError("SyntaxError", "Invalid URL");
      this.#headers = new Headers();
      [this.status, this.statusText, this.responseURL, this.#bytes, this.#value] = [0, "", "", null, undefined];
      this.#state(1);
    }
    setRequestHeader(k, v) {
      if (this.readyState !== 1) throw internal.domError("InvalidStateError", "The object's state must be OPENED.");
      this.#headers.append(k, v);
    }
    overrideMimeType(kind) { this.#kind = String(kind); }
    #state(n) {
      this.readyState = n;
      this.dispatchEvent(new Event("readystatechange"));
    }
    #stop() {
      if (this.#id) internal.stopFetch(this.#id);
      clearTimeout(this.#timer);
      this.#id = 0;
    }
    #fire(kind) {
      const loaded = this.#bytes?.length ?? this.#parts.reduce((n, p) => n + p.length, 0);
      const total = Number(this.getResponseHeader("content-length")) || 0;
      this.dispatchEvent(new ProgressEvent(kind, { loaded, total, lengthComputable: total > 0 }));
    }
    #finish(kind) {
      this.#stop();
      this.#bytes = kind === "load" ? internal.concat(this.#parts) : null;
      this.#parts = [];
      if (kind !== "load") [this.status, this.statusText] = [0, ""];
      this.#state(4);
      this.#fire(kind);
      this.#fire("loadend");
    }
    send(body = null) {
      if (this.readyState !== 1 || this.#id) throw internal.domError("InvalidStateError", "The object's state must be OPENED.");
      let bytes = null;
      if (body !== null && this.#method !== "GET" && this.#method !== "HEAD") {
        let type;
        [bytes, type] = readBody(body);
        if (type && !this.#headers.has("content-type")) this.#headers.set("content-type", type);
      }
      if (this.timeout > 0) this.#timer = setTimeout(() => this.#id && this.#finish("timeout"), this.timeout);
      this.#fire("loadstart");
      this.#id = send(this.#method, this.#url, this.#headers, bytes, true, {
        head: (status, text, flat, url) => {
          [this.status, this.statusText, this.responseURL, this.#answer] = [status, text, url, flat];
          this.#state(2);
        },
        data: (part) => {
          this.#parts.push(part);
          if (this.readyState !== 3) this.#state(3);
          this.#fire("progress");
        },
        end: () => this.#finish("load"),
        fail: () => this.#finish("error"),
      });
    }
    abort() {
      if (this.#id) this.#finish("abort");
      this.readyState = 0;
    }
    getResponseHeader(name) {
      const all = [];
      for (let i = 0; i < this.#answer.length; i += 2) {
        if (this.#answer[i].toLowerCase() === String(name).toLowerCase()) all.push(this.#answer[i + 1]);
      }
      return all.length ? all.join(", ") : null;
    }
    getAllResponseHeaders() {
      const all = [];
      for (let i = 0; i < this.#answer.length; i += 2) all.push(`${this.#answer[i].toLowerCase()}: ${this.#answer[i + 1]}\r\n`);
      return all.sort().join("");
    }
    get responseText() {
      if (this.responseType !== "" && this.responseType !== "text") {
        throw internal.domError("InvalidStateError", "The value is only accessible if the object's 'responseType' is '' or 'text'.");
      }
      return decode(this.#bytes ?? internal.concat(this.#parts));
    }
    get response() {
      const { responseType } = this;
      if (responseType === "" || responseType === "text") return this.responseText;
      if (this.readyState !== 4 || !this.#bytes) return null;
      if (this.#value !== undefined) return this.#value;
      const type = this.#kind ?? this.getResponseHeader("content-type") ?? "";
      const read = {
        json: () => {
          try {
            return JSON.parse(decode(this.#bytes));
          } catch {
            return null;
          }
        },
        arraybuffer: () => this.#bytes.slice().buffer,
        blob: () => new Blob([this.#bytes], { type }),
        document: () => new DOMParser().parseFromString(decode(this.#bytes), "text/html"),
      };
      return (this.#value = read[responseType]?.() ?? null);
    }
    get responseXML() { return null; }
  }
  for (const c of [XMLHttpRequest, XMLHttpRequest.prototype]) {
    Object.entries({ UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 }).forEach(([k, value]) => Object.defineProperty(c, k, { value }));
  }
  internal.handlers(XMLHttpRequest.prototype, "readystatechange");

  /** Messages that a server sends one after the other. */
  class EventSource extends EventTarget {
    readyState = 0;
    #url;
    #id = 0;
    #last = "";
    #wait = 3000;
    #timer = 0;
    constructor(url) {
      super();
      this.#url = internal.parseUrl(String(url), document.baseURI)?.[0];
      if (!this.#url) throw internal.domError("SyntaxError", `Cannot open an EventSource to '${url}'.`);
      this.#connect();
    }
    get url() { return this.#url; }
    #connect() {
      const headers = [["accept", "text/event-stream"], ["cache-control", "no-store"]];
      if (this.#last) headers.push(["last-event-id", this.#last]);
      const decoder = new TextDecoder();
      let rest = "";
      let [data, kind] = [[], ""];
      const line = (l) => {
        if (l === "") {
          if (data.length) {
            const init = { data: data.join("\n"), lastEventId: this.#last, origin: new URL(this.#url).origin };
            this.dispatchEvent(new MessageEvent(kind || "message", init));
          }
          [data, kind] = [[], ""];
          return;
        }
        const at = l.indexOf(":");
        const name = at < 0 ? l : l.slice(0, at);
        const value = at < 0 ? "" : l.slice(at + 1).replace(/^ /, "");
        if (name === "data") data.push(value);
        else if (name === "event") kind = value;
        else if (name === "id") this.#last = value;
        else if (name === "retry" && /^\d+$/.test(value)) this.#wait = Number(value);
      };
      const again = () => {
        this.#id = 0;
        if (this.readyState === 2) return;
        this.readyState = 0;
        this.dispatchEvent(new Event("error"));
        if (this.readyState !== 2) this.#timer = setTimeout(() => this.#connect(), this.#wait);
      };
      this.#id = send("GET", this.#url, headers, null, true, {
        head: (status, _, flat) => {
          const type = flat[flat.findIndex((k, i) => i % 2 === 0 && k.toLowerCase() === "content-type") + 1] ?? "";
          if (status !== 200 || !type.startsWith("text/event-stream")) {
            this.close();
            this.dispatchEvent(new Event("error"));
            return;
          }
          this.readyState = 1;
          this.dispatchEvent(new Event("open"));
        },
        data: (bytes) => {
          const lines = (rest + decoder.decode(bytes, { stream: true })).split(/\r\n|\n|\r/);
          rest = lines.pop();
          for (const l of lines) if (this.readyState === 1) line(l);
        },
        end: again,
        fail: again,
      });
    }
    close() {
      this.readyState = 2;
      clearTimeout(this.#timer);
      if (this.#id) internal.stopFetch(this.#id);
      this.#id = 0;
    }
  }
  Object.assign(EventSource, { CONNECTING: 0, OPEN: 1, CLOSED: 2 });
  internal.handlers(EventSource.prototype, "open message error");

  const all = {
    Blob, File, FileReader, FormData, Headers, Request, Response, XMLHttpRequest, ReadableStream, EventSource,
  };
  for (const [name, c] of Object.entries(all)) tag(c, name);
  return {
    ...all,
    fetch,
    /** What a form sends and the type of it. Without a type it goes into the address. */
    $formBody: (form, by, type) => {
      const list = new FormData(form, by ?? undefined);
      if (type === "multipart/form-data") return readBody(list);
      const pairs = [...list].map(([k, v]) => [k, typeof v === "string" ? v.replace(/\r?\n/g, "\r\n") : v.name]);
      if (type === "text/plain") return [encoder(pairs.map(([k, v]) => `${k}=${v}\r\n`).join("")), type];
      return [encoder(new URLSearchParams(pairs).toString()), "application/x-www-form-urlencoded"];
    },
    $blobBytes: (b) => (b instanceof Blob ? bytesOf(b) : null),
    $makeBlob: (bytes, type) => new Blob([bytes], { type }),
    $makeFile: (bytes, name, type, lastModified) => new File([bytes], name, { type, lastModified }),
  };
}
