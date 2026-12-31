(internal) => {
  const NodeFilter = Object.freeze({
    FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
    SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_ATTRIBUTE: 2, SHOW_TEXT: 4, SHOW_CDATA_SECTION: 8,
    SHOW_PROCESSING_INSTRUCTION: 64, SHOW_COMMENT: 128, SHOW_DOCUMENT: 256, SHOW_DOCUMENT_TYPE: 512,
    SHOW_DOCUMENT_FRAGMENT: 1024,
  });
  const ACCEPT = 1;
  const REJECT = 2;
  const SKIP = 3;

  const judge = (w, n) => {
    if (!((w.whatToShow >>> (n.nodeType - 1)) & 1)) return SKIP;
    const f = w.filter;
    if (!f) return ACCEPT;
    return typeof f === "function" ? f(n) : f.acceptNode(n);
  };

  class TreeWalker {
    constructor(root, whatToShow = 0xffffffff, filter = null) {
      this.root = root;
      this.whatToShow = whatToShow >>> 0;
      this.filter = filter;
      this.currentNode = root;
    }
    parentNode() {
      let n = this.currentNode;
      while (n && n !== this.root) {
        n = n.parentNode;
        if (n && judge(this, n) === ACCEPT) return (this.currentNode = n);
      }
      return null;
    }
    #child(first) {
      const [start, side] = first ? ["firstChild", "nextSibling"] : ["lastChild", "previousSibling"];
      let n = this.currentNode[start];
      while (n) {
        const r = judge(this, n);
        if (r === ACCEPT) return (this.currentNode = n);
        if (r === SKIP && n[start]) {
          n = n[start];
          continue;
        }
        while (n && !n[side]) {
          n = n.parentNode;
          if (!n || n === this.root || n === this.currentNode) return null;
        }
        n = n && n[side];
      }
      return null;
    }
    firstChild() { return this.#child(true); }
    lastChild() { return this.#child(false); }
    #sibling(next) {
      const [side, start] = next ? ["nextSibling", "firstChild"] : ["previousSibling", "lastChild"];
      let n = this.currentNode;
      if (n === this.root) return null;
      for (;;) {
        let s = n[side];
        while (s) {
          n = s;
          const r = judge(this, n);
          if (r === ACCEPT) return (this.currentNode = n);
          s = r === REJECT ? n[side] : n[start] ?? n[side];
        }
        n = n.parentNode;
        if (!n || n === this.root || judge(this, n) === ACCEPT) return null;
      }
    }
    nextSibling() { return this.#sibling(true); }
    previousSibling() { return this.#sibling(false); }
    nextNode() {
      let n = this.currentNode;
      let r = ACCEPT;
      for (;;) {
        while (r !== REJECT && n.firstChild) {
          n = n.firstChild;
          r = judge(this, n);
          if (r === ACCEPT) return (this.currentNode = n);
        }
        while (n !== this.root && !n.nextSibling) n = n.parentNode ?? this.root;
        if (n === this.root) return null;
        n = n.nextSibling;
        r = judge(this, n);
        if (r === ACCEPT) return (this.currentNode = n);
      }
    }
    previousNode() {
      let n = this.currentNode;
      while (n !== this.root) {
        let s = n.previousSibling;
        while (s) {
          n = s;
          let r = judge(this, n);
          while (r !== REJECT && n.lastChild) {
            n = n.lastChild;
            r = judge(this, n);
          }
          if (r === ACCEPT) return (this.currentNode = n);
          s = n.previousSibling;
        }
        if (n === this.root || !n.parentNode) return null;
        n = n.parentNode;
        if (judge(this, n) === ACCEPT) return (this.currentNode = n);
      }
      return null;
    }
  }

  class NodeIterator {
    #before = true;
    constructor(root, whatToShow = 0xffffffff, filter = null) {
      this.root = root;
      this.whatToShow = whatToShow >>> 0;
      this.filter = filter;
      this.referenceNode = root;
    }
    get pointerBeforeReferenceNode() { return this.#before; }
    nextNode() {
      let n = this.referenceNode;
      for (;;) {
        if (this.#before) {
          this.#before = false;
        } else if (n.firstChild) {
          n = n.firstChild;
        } else {
          while (n !== this.root && !n.nextSibling) n = n.parentNode ?? this.root;
          if (n === this.root) return null;
          n = n.nextSibling;
        }
        if (judge(this, n) === ACCEPT) return (this.referenceNode = n);
      }
    }
    previousNode() {
      let n = this.referenceNode;
      for (;;) {
        if (!this.#before) {
          this.#before = true;
        } else {
          if (n === this.root) return null;
          if (n.previousSibling) {
            n = n.previousSibling;
            while (n.lastChild) n = n.lastChild;
          } else {
            n = n.parentNode;
          }
          if (!n) return null;
        }
        if (judge(this, n) === ACCEPT) return (this.referenceNode = n);
      }
    }
    detach() {}
  }
  return { NodeFilter, TreeWalker, NodeIterator };
}
