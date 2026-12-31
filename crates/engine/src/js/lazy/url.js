(internal) => {
  class URLSearchParams {
    #list = [];
    #owner = null;

    constructor(init = "") {
      if (typeof init === "object" && init !== null) {
        if (typeof init[Symbol.iterator] === "function") {
          for (const pair of init) {
            const [k, v, ...rest] = pair;
            if (v === undefined || rest.length) throw new TypeError("Sequence initializer must only contain pair elements");
            this.#list.push([String(k), String(v)]);
          }
        } else {
          for (const k of Object.keys(init)) this.#list.push([k, String(init[k])]);
        }
      } else {
        const text = String(init);
        this.#list = internal.decodeForm(text.startsWith("?") ? text.slice(1) : text);
      }
    }
    static follow(params, owner) { params.#owner = owner; }
    static read(params, text) { params.#list = internal.decodeForm(text); }

    #changed() { if (this.#owner) this.#owner(this.toString()); }
    get size() { return this.#list.length; }
    append(k, v) {
      this.#list.push([String(k), String(v)]);
      this.#changed();
    }
    delete(k, v) {
      this.#list = this.#list.filter((e) => e[0] !== String(k) || (v !== undefined && e[1] !== String(v)));
      this.#changed();
    }
    get(k) { return this.#list.find((e) => e[0] === String(k))?.[1] ?? null; }
    getAll(k) { return this.#list.filter((e) => e[0] === String(k)).map((e) => e[1]); }
    has(k, v) { return this.#list.some((e) => e[0] === String(k) && (v === undefined || e[1] === String(v))); }
    set(k, v) {
      k = String(k);
      const first = this.#list.find((e) => e[0] === k);
      if (first) {
        first[1] = String(v);
        this.#list = this.#list.filter((e) => e === first || e[0] !== k);
      } else {
        this.#list.push([k, String(v)]);
      }
      this.#changed();
    }
    sort() {
      this.#list.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
      this.#changed();
    }
    forEach(f, self) { for (const [k, v] of this.#list) f.call(self, v, k, this); }
    *entries() { for (const [k, v] of this.#list) yield [k, v]; }
    *keys() { for (const e of this.#list) yield e[0]; }
    *values() { for (const e of this.#list) yield e[1]; }
    [Symbol.iterator]() { return this.entries(); }
    toString() { return internal.encodeForm(this.#list); }
  }
  const { follow, read } = URLSearchParams;
  delete URLSearchParams.follow;
  delete URLSearchParams.read;

  const PARTS = ["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash", "origin"];

  class URL {
    #parts;
    #params = null;

    constructor(url, base) {
      const parts = internal.parseUrl(String(url), base === undefined ? undefined : String(base));
      if (!parts) throw new TypeError(`Failed to construct 'URL': Invalid URL`);
      this.#parts = parts;
    }
    static set(url, i, v) {
      const parts = i ? internal.setUrl(url.#parts[0], PARTS[i], v) : internal.parseUrl(v);
      if (!parts) {
        if (i) return;
        throw new TypeError("Failed to set the 'href' property on 'URL': Invalid URL");
      }
      url.#parts = parts;
      if (url.#params && (i === 0 || i === 8)) read(url.#params, parts[8].slice(1));
    }
    static get(url, i) { return url.#parts[i]; }

    get searchParams() {
      if (!this.#params) {
        this.#params = new URLSearchParams(this.#parts[8]);
        follow(this.#params, (text) => { this.#parts = internal.setUrl(this.#parts[0], "search", text); });
      }
      return this.#params;
    }
    toString() { return this.#parts[0]; }
    toJSON() { return this.#parts[0]; }

    static canParse(url, base) {
      return !!internal.parseUrl(String(url), base === undefined ? undefined : String(base));
    }
    static parse(url, base) { return URL.canParse(url, base) ? new URL(url, base) : null; }
    static createObjectURL(blob) {
      // Files belong to this script, which is read first if it has not been.
      if (!(blob instanceof Blob)) throw new TypeError("parameter 1 is not of type 'Blob'.");
      return internal.addBlob(internal.blobBytes(blob), blob.type);
    }
    static revokeObjectURL(url) { internal.removeBlob(String(url)); }
  }
  const { get, set } = URL;
  delete URL.get;
  delete URL.set;
  PARTS.forEach((name, i) => {
    Object.defineProperty(URL.prototype, name, {
      get() { return get(this, i); },
      set: name === "origin" ? undefined : function (v) { set(this, i, String(v)); },
      enumerable: true,
      configurable: true,
    });
  });
  Object.defineProperty(URL.prototype, Symbol.toStringTag, { value: "URL", configurable: true });
  Object.defineProperty(URLSearchParams.prototype, Symbol.toStringTag, { value: "URLSearchParams", configurable: true });
  return { URL, URLSearchParams };
}
