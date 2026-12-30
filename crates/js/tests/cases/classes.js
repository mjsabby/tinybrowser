class Base {
  #secret = 1; static #count = 0; pub = 'p'; static sfield = Base.name + '!'; ['comp' + 'uted'] = 2; fn = () => this.#secret;
  constructor(x) { this.x = x; Base.#count++ } get secret() { return this.#secret } set secret(v) { this.#secret = v } #priv() { return 'priv' + this.#secret } callPriv() { return this.#priv() }
  static get count() { return Base.#count } static create(...a) { return new this(...a) } has(o) { return #secret in o } static { this.block = 'static block ' + this.#count } toString() { return `Base(${this.x})` } get tag() { return 'BaseTag' }
  get #acc() { return this.#secret * 2 } set #acc(v) { this.#secret = v / 2 } acc() { this.#acc = 10; this.#secret += 1; return [this.#acc, this.#secret, this.#secret++, ++this.#secret] }
}
class Derived extends Base { y = this.x + 1; constructor(x) { super(x * 2); this.z = super.toString() } toString() { return 'Derived:' + super.toString() } get secret() { return super.secret + 100 } set secret(v) { super.secret = v } static create(...a) { const r = super.create(...a); r.made = true; return r } }
const b = new Base(1), d = new Derived(5), m = Derived.create(7);
console.log(b, d, m); console.log(Base.count, Base.sfield, Base.block, Derived.sfield, b.fn(), d.fn(), b.callPriv(), d.has(b), d.has({}), `${d}`, d.secret); d.secret = 50; console.log(d.secret, b.acc());
console.log(Object.getOwnPropertyNames(Base.prototype).join(), Object.keys(b), typeof Base, Base.length, Derived.name, Object.getPrototypeOf(Derived) === Base, d instanceof Base, d.constructor.name);
const t = (f) => { try { return f() } catch (e) { return e.name + ': ' + e.message } };
console.log(t(() => Base()), '|', t(() => new (class extends Base { constructor() { } })), '|', t(() => new (class extends Base { constructor() { this.x = 1; super() } })), '|', t(() => new (class extends null { constructor() { super() } })) , '|', t(() => class extends 5 { }));
console.log(t(() => { class A { #p = 1; static read(o) { return o.#p } } return A.read({}) }), '|', t(() => { class A { #p = 1; static write(o) { o.#p = 2 } } A.write({}) }));
class Arr extends Array { sum() { return this.reduce((a, b) => a + b, 0) } } const ar = new Arr(); ar.push(1, 2, 3); console.log(ar, ar.sum(), ar.length, Array.isArray(ar), ar instanceof Arr); ar.length = 1; console.log(ar);
class Err extends Error { constructor(m) { super(m); this.name = this.constructor.name } } console.log(String(new Err('bad')), new Err('x') instanceof Err, Object.prototype.toString.call(new Err('')));
class M2 extends Map { get(k) { return super.get(k) ?? 'default' } } const mm = new M2([['a', 1]]); console.log(mm.get('a'), mm.get('b'), mm.size, mm);
const mixin = (B) => class extends B { mixed() { return 'mixed ' + this.x } }; class Mixed extends mixin(Base) { } console.log(new Mixed(3).mixed(), Mixed.name, Object.getPrototypeOf(Mixed).name);
const Anon = class { }; const Named = class Inner { static n() { return Inner.name } }; console.log(Anon.name, Named.name, Named.n(), new Anon(), new Named());
class G { *[Symbol.iterator]() { yield* [1, 2, 3] } static async *ag() { yield 1 } async am() { return 1 } } console.log([...new G()], G.ag.constructor.name, new G().am().constructor.name);
class Acc { static #inst; static get inst() { return Acc.#inst ??= new Acc() } } console.log(Acc.inst === Acc.inst);
class NT { constructor() { this.nt = new.target.name } } class NT2 extends NT { } console.log(new NT().nt, new NT2().nt, Reflect.construct(NT, [], NT2) instanceof NT2, (function () { return new.target })());
class F1 { a = 1; b = this.a + 1; static c = 3; static d = this.c + 1; 'quoted key' = 1; 5 = 'five'; static async = 1; get = 2; set = 3; static static = 4 } console.log(new F1(), F1.c, F1.d, F1.async, F1.static);
const objSuper = { __proto__: { hi() { return 'proto hi ' + this.n } }, n: 1, hi() { return 'own ' + super.hi() } }; console.log(objSuper.hi());
class Chain { v = 0; add(n) { this.v += n; return this } get value() { return this.v } } console.log(new Chain().add(1).add(2).value);
console.log(class { }.name === '', (class X { }).toString(), Object.getOwnPropertyDescriptor(Base.prototype, 'callPriv').enumerable, Object.getOwnPropertyDescriptor(Base, 'prototype').writable);
class S { static m() { return 'S' } } class S2 extends S { static m() { return super.m() + '2' } } console.log(S2.m()); console.log(new (class { constructor() { return { over: 1 } } })());
class Ref { constructor(v) { this.v = v } [Symbol.toPrimitive](hint) { return hint === 'number' ? this.v : hint + this.v } } const r = new Ref(5); console.log(+r, `${r}`, r + 1, r * 2, r > 4, r == 'default5');
class Cmp { constructor(v) { this.v = v } valueOf() { return this.v } } console.log(new Cmp(3) > new Cmp(2), new Cmp(3) + new Cmp(2), [new Cmp(3), new Cmp(1)].sort((a, b) => a - b).map(c => c.v));
class Obs { #l = new Set(); on(f) { this.#l.add(f); return () => this.#l.delete(f) } emit(...a) { this.#l.forEach(f => f(...a)) } } const ob = new Obs(); const off = ob.on((x) => console.log('got', x)); ob.emit(1); off(); ob.emit(2);
class LinkedList { #head = null; #size = 0; push(v) { this.#head = { v, next: this.#head }; this.#size++ } *[Symbol.iterator]() { for (let n = this.#head; n; n = n.next) yield n.v } get size() { return this.#size } } const ll = new LinkedList(); for (let i = 0; i < 1000; i++) ll.push(i); console.log(ll.size, [...ll].slice(0, 3), Math.max(...ll));
