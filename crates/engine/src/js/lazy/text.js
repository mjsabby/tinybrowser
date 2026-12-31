(internal) => {
  class TextEncoder {
    get encoding() { return "utf-8"; }
    encode(text = "") { return internal.encode(String(text)); }
    encodeInto(text, to) {
      let read = 0;
      let written = 0;
      for (const c of String(text)) {
        const bytes = internal.encode(c);
        if (written + bytes.length > to.length) break;
        to.set(bytes, written);
        written += bytes.length;
        read += c.length;
      }
      return { read, written };
    }
  }

  const LABELS = {
    "utf-8": "utf-8", utf8: "utf-8", "unicode-1-1-utf-8": "utf-8",
    "utf-16le": "utf-16le", "utf-16": "utf-16le", "utf-16be": "utf-16be",
    "windows-1252": "windows-1252", "iso-8859-1": "windows-1252", latin1: "windows-1252", ascii: "windows-1252", "us-ascii": "windows-1252",
  };

  class TextDecoder {
    #encoding;
    #fatal;
    #ignoreBOM;
    #rest = null;
    #begun = false;

    constructor(label = "utf-8", { fatal = false, ignoreBOM = false } = {}) {
      this.#encoding = LABELS[String(label).trim().toLowerCase()];
      if (!this.#encoding) throw new RangeError(`The encoding label provided ('${label}') is invalid.`);
      this.#fatal = !!fatal;
      this.#ignoreBOM = !!ignoreBOM;
    }
    get encoding() { return this.#encoding; }
    get fatal() { return this.#fatal; }
    get ignoreBOM() { return this.#ignoreBOM; }

    decode(input, { stream = false } = {}) {
      let bytes = input === undefined ? new Uint8Array() : input;
      if (this.#rest) {
        const more = ArrayBuffer.isView(bytes) ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength) : new Uint8Array(bytes);
        bytes = internal.concat([this.#rest, more]);
        this.#rest = null;
      }
      const result = internal.decode(bytes, this.#encoding, this.#fatal, !!stream);
      if (!result) {
        this.#begun = false;
        throw new TypeError("The encoded data was not valid.");
      }
      let [text, rest] = result;
      if (rest.length) this.#rest = rest;
      if (!this.#begun && !this.#ignoreBOM && text.charCodeAt(0) === 0xfeff) text = text.slice(1);
      this.#begun = stream && (this.#begun || text !== "");
      return text;
    }
  }

  const atob = (text) => {
    const v = internal.fromBase64(String(text));
    if (v === null) {
      throw internal.domError("InvalidCharacterError", "The string to be decoded is not correctly encoded.");
    }
    return v;
  };
  const btoa = (text) => {
    const v = internal.toBase64(String(text));
    if (v === null) {
      throw internal.domError("InvalidCharacterError", "The string to be encoded contains characters outside of the Latin1 range.");
    }
    return v;
  };
  return { TextEncoder, TextDecoder, atob, btoa };
}
