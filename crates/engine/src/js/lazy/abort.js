(internal) => {
  const token = {};

  class AbortSignal extends EventTarget {
    #aborted = false;
    #reason = undefined;
    #followers = [];

    constructor(key) {
      if (key !== token) throw new TypeError("Illegal constructor");
      super();
    }
    get aborted() { return this.#aborted; }
    get reason() { return this.#reason; }
    throwIfAborted() {
      if (this.#aborted) throw this.#reason;
    }

    static make() { return new AbortSignal(token); }
    static stop(signal, reason) {
      if (signal.#aborted) return;
      signal.#aborted = true;
      signal.#reason = reason === undefined ? internal.domError("AbortError", "signal is aborted without reason") : reason;
      signal.dispatchEvent(new Event("abort"));
      for (const f of signal.#followers.splice(0)) AbortSignal.stop(f, signal.#reason);
    }

    static abort(reason) {
      const s = make();
      stop(s, reason);
      return s;
    }
    static timeout(ms) {
      const s = make();
      setTimeout(() => stop(s, internal.domError("TimeoutError", "signal timed out")), ms);
      return s;
    }
    static any(signals) {
      const s = make();
      for (const o of signals) {
        if (o.aborted) {
          stop(s, o.reason);
          break;
        }
        o.#followers.push(s);
      }
      return s;
    }
  }
  const { make, stop } = AbortSignal;
  delete AbortSignal.make;
  delete AbortSignal.stop;
  internal.handlers(AbortSignal.prototype, "abort");

  class AbortController {
    #signal = make();
    get signal() { return this.#signal; }
    abort(reason) { stop(this.#signal, reason); }
  }
  return { AbortController, AbortSignal };
}
