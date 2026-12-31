(internal) => {
  class DOMPoint {
    constructor(x = 0, y = 0, z = 0, w = 1) {
      this.x = +x;
      this.y = +y;
      this.z = +z;
      this.w = +w;
    }
    static fromPoint(p = {}) { return new DOMPoint(p.x, p.y, p.z, p.w); }
    matrixTransform(m) { return DOMMatrix.fromMatrix(m).transformPoint(this); }
    toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
  }

  const NAMES = ["a", "b", "c", "d", "e", "f"];
  const LONG = { m11: "a", m12: "b", m21: "c", m22: "d", m41: "e", m42: "f" };
  const RADIANS = Math.PI / 180;

  /** Only for the plane; the parts for depth are those of the identity. */
  class DOMMatrix {
    constructor(init) {
      let v = [1, 0, 0, 1, 0, 0];
      if (typeof init === "string") {
        v = internal.parseTransform(init);
        if (!v) throw internal.domError("SyntaxError", `Failed to parse '${init}'.`);
      } else if (init !== undefined && init !== null) {
        v = Array.from(init, Number);
        if (v.length === 16) v = [v[0], v[1], v[4], v[5], v[12], v[13]];
        if (v.length !== 6) {
          throw new TypeError("The sequence must contain 6 elements for a 2D matrix or 16 elements for a 3D matrix.");
        }
      }
      for (let i = 0; i < 6; i++) this[NAMES[i]] = v[i];
    }
    static fromMatrix(m = {}) {
      return new DOMMatrix([
        m.a ?? m.m11 ?? 1, m.b ?? m.m12 ?? 0, m.c ?? m.m21 ?? 0, m.d ?? m.m22 ?? 1, m.e ?? m.m41 ?? 0, m.f ?? m.m42 ?? 0,
      ]);
    }
    static fromFloat32Array(v) { return new DOMMatrix(v); }
    static fromFloat64Array(v) { return new DOMMatrix(v); }

    get is2D() { return true; }
    get isIdentity() {
      return this.a === 1 && this.b === 0 && this.c === 0 && this.d === 1 && this.e === 0 && this.f === 0;
    }

    #set(a, b, c, d, e, f) {
      this.a = a;
      this.b = b;
      this.c = c;
      this.d = d;
      this.e = e;
      this.f = f;
      return this;
    }
    multiplySelf(m) {
      const o = m instanceof DOMMatrix ? m : DOMMatrix.fromMatrix(m);
      const { a, b, c, d, e, f } = this;
      return this.#set(
        a * o.a + c * o.b, b * o.a + d * o.b, a * o.c + c * o.d, b * o.c + d * o.d,
        a * o.e + c * o.f + e, b * o.e + d * o.f + f,
      );
    }
    preMultiplySelf(m) {
      const { a, b, c, d, e, f } = DOMMatrix.fromMatrix(m).multiplySelf(this);
      return this.#set(a, b, c, d, e, f);
    }
    translateSelf(x = 0, y = 0) { return this.multiplySelf(new DOMMatrix([1, 0, 0, 1, x, y])); }
    scaleSelf(x = 1, y = x, z = 1, ox = 0, oy = 0) {
      return this.translateSelf(ox, oy).multiplySelf(new DOMMatrix([x, 0, 0, y, 0, 0])).translateSelf(-ox, -oy);
    }
    rotateSelf(x = 0, y, z) {
      const angle = (y === undefined && z === undefined ? x : z ?? 0) * RADIANS;
      const [s, c] = [Math.sin(angle), Math.cos(angle)];
      return this.multiplySelf(new DOMMatrix([c, s, -s, c, 0, 0]));
    }
    rotateFromVectorSelf(x = 0, y = 0) { return this.rotateSelf(Math.atan2(y, x) / RADIANS); }
    skewXSelf(x = 0) { return this.multiplySelf(new DOMMatrix([1, 0, Math.tan(x * RADIANS), 1, 0, 0])); }
    skewYSelf(y = 0) { return this.multiplySelf(new DOMMatrix([1, Math.tan(y * RADIANS), 0, 1, 0, 0])); }
    invertSelf() {
      const { a, b, c, d, e, f } = this;
      const k = a * d - b * c;
      if (!k || !isFinite(k)) return this.#set(NaN, NaN, NaN, NaN, NaN, NaN);
      return this.#set(d / k, -b / k, -c / k, a / k, (c * f - d * e) / k, (b * e - a * f) / k);
    }

    #copy() { return DOMMatrix.fromMatrix(this); }
    multiply(m) { return this.#copy().multiplySelf(m); }
    translate(x, y) { return this.#copy().translateSelf(x, y); }
    scale(...v) { return this.#copy().scaleSelf(...v); }
    scaleNonUniform(x, y) { return this.#copy().scaleSelf(x, y); }
    rotate(...v) { return this.#copy().rotateSelf(...v); }
    rotateFromVector(x, y) { return this.#copy().rotateFromVectorSelf(x, y); }
    skewX(v) { return this.#copy().skewXSelf(v); }
    skewY(v) { return this.#copy().skewYSelf(v); }
    flipX() { return this.#copy().scaleSelf(-1, 1); }
    flipY() { return this.#copy().scaleSelf(1, -1); }
    inverse() { return this.#copy().invertSelf(); }

    transformPoint(p = {}) {
      const { x = 0, y = 0, z = 0, w = 1 } = p;
      return new DOMPoint(this.a * x + this.c * y + this.e * w, this.b * x + this.d * y + this.f * w, z, w);
    }
    #all() { return [this.a, this.b, 0, 0, this.c, this.d, 0, 0, 0, 0, 1, 0, this.e, this.f, 0, 1]; }
    toFloat32Array() { return new Float32Array(this.#all()); }
    toFloat64Array() { return new Float64Array(this.#all()); }
    toString() { return `matrix(${NAMES.map((n) => this[n]).join(", ")})`; }
    toJSON() {
      const { a, b, c, d, e, f } = this;
      return { a, b, c, d, e, f, is2D: true, isIdentity: this.isIdentity };
    }
  }
  for (const [long, short] of Object.entries(LONG)) {
    Object.defineProperty(DOMMatrix.prototype, long, {
      get() { return this[short]; },
      set(v) { this[short] = +v; },
      configurable: true,
    });
  }
  for (const [name, v] of [["m13", 0], ["m14", 0], ["m23", 0], ["m24", 0], ["m31", 0], ["m32", 0], ["m33", 1], ["m34", 0], ["m43", 0], ["m44", 1]]) {
    Object.defineProperty(DOMMatrix.prototype, name, { value: v, configurable: true });
  }
  return {
    DOMPoint, DOMPointReadOnly: DOMPoint, SVGPoint: DOMPoint,
    DOMMatrix, DOMMatrixReadOnly: DOMMatrix, SVGMatrix: DOMMatrix, WebKitCSSMatrix: DOMMatrix,
  };
}
