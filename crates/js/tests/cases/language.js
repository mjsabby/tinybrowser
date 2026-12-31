// Core language semantics.
let log = [];
const t = (f) => { try { return f() } catch (e) { return e.name + ': ' + e.message } };
console.log(1 + 2 * 3 ** 2 % 5, 7 / 2 | 0, -7 % 3, 2 ** -1, (-2) ** 2, 5 & 3, 5 | 3, 5 ^ 3, ~5, 1 << 31, -1 >>> 0, -1 >> 1);
console.log('5' * '2', '5' + 2, 5 + '2', '5' - 2, +'0x1f', +'', +' 12 ', +'1e3', +'1_0', +[], +{}, +[5], null + 1, undefined + 1, true + true);
console.log(1 < 2 < 3, 3 > 2 > 1, 'b' > 'a', 'B' > 'a', '10' < '9', 10 < '9', null >= 0, undefined == null, NaN != NaN, null == 0);
console.log([] + [], [] + {}, [1, 2] + [3], `${[1, [2, 3]]}`, String(null), String([null]), String([undefined, 1]));
console.log(typeof null, typeof undefined, typeof (() => 1), typeof Symbol(), typeof 1n, typeof undeclared, typeof class {});
console.log(0 === -0, Object.is(0, -0), 1 / -0, [NaN].includes(NaN), [NaN].indexOf(NaN));
// Scoping and closures
const fns = []; for (let i = 0; i < 3; i++) fns.push(() => i++); console.log(fns.map(f => f() + f()));
{ let x = 1; { let x = 2; log.push(x) } log.push(x) } console.log(log);
console.log(t(() => { q; let q = 1 }), '|', t(() => { const c = 1; c = 2 }), '|', t(() => missing), '|', t(() => null.x), '|', t(() => undefined.y()), '|', t(() => log.z()), '|', t(() => log[0]()));
console.log(t(() => ({ a: { } }).a.b.c), '|', t(() => { let o = { a: 1 }; o.a() }), '|', t(() => { const arrow = () => 1; new arrow() }), '|', t(() => [...1]), '|', t(() => { const o = {}; let [a] = o; }).slice(0, 9));
function hoisted() { return inner(); function inner() { return 'hoisted' } } console.log(hoisted());
var counter = (() => { let n = 0; return { inc: () => ++n, get value() { return n } } })(); counter.inc(); counter.inc(); console.log(counter.value);
// Labels, switch, loops
outer: for (let i = 0; i < 4; i++) { for (let j = 0; j < 4; j++) { if (j === 2) continue outer; if (i === 2) break outer; log.push(i * 10 + j) } } console.log(log.join());
const sw = (x) => { let r = ''; switch (x) { case 1: r += 'one'; case 2: r += 'two'; break; default: r += 'def'; case 3: r += 'three' } return r }; console.log([1, 2, 3, 4].map(sw));
let n = 0; do { n++; if (n === 3) continue; if (n > 5) break } while (n < 10); console.log(n);
for (const k in { b: 1, a: 2, 1: 3, 0: 4 }) log.push(k); console.log(log.slice(-4));
for (const [k, v] of Object.entries({ x: 1, y: 2 })) log.push(k + v); console.log(log.slice(-2));
// try/finally control flow
const fin = (x) => { try { if (x) return 'try'; throw new Error('e') } catch (e) { return 'catch' } finally { log.push('fin') } }; console.log(fin(1), fin(0), log.slice(-2));
console.log((() => { for (const x of [1, 2, 3]) { try { if (x === 2) continue; if (x === 3) return 'r' + x } finally { log.push('f' + x) } } })(), log.slice(-3));
console.log((() => { try { return 'a' } finally { return 'b' } })(), (() => { l: try { return 1 } finally { break l } return 2 })());
// Destructuring
const { a, b: { c = 5, ...restB } = {}, ...rest } = { a: 1, b: { d: 2, e: 3 }, f: 4, g: 5 }; console.log(a, c, restB, rest);
const [x, , y = 10, ...zs] = [1, 2, undefined, 4, 5]; console.log(x, y, zs);
let p = 1, q = 2; [p, q] = [q, p]; console.log(p, q); ({ p, r: q = 7 } = { p: 9 }); console.log(p, q);
const dflt = ({ a = 1, b = a + 1 } = {}, [c1, d1] = [a, 4]) => [a, b, c1, d1]; let z = { arr: [] }; [z.k, z.arr[1]] = [1, 2]; console.log(dflt(), dflt({ a: 5 }, 'xy'), z);
console.log((({ length }) => length)('hello'), (([a, b]) => b + a)('xy'), (function (a, b = 2, ...c) { return [arguments.length, a, b, c] })(1, undefined, 3, 4));
// Optional chaining, nullish, logical assignment
const o = { a: { b: () => 'called', n: null }, z: 0 }; console.log(o?.a?.b?.(), o.x?.y.z.w, o.a.n?.k, o.nope?.(), o.z ?? 5, o.z || 5, o.a.n ?? 'dflt');
o.z ||= 3; o.a.n ??= 4; o.z &&= o.z + 1; console.log(o.z, o.a.n); console.log(delete o.a, o, delete o?.zz);
// Spread
console.log([...'héllo'], [...[1, , 3]], { ...'ab', ...[9], ...null, k: 1 }, Math.max(...[1, 5, 3], 4), [...new Set([1, 1, 2])], [...new Map([[1, 2]])]);
// Template literals, tagged
const tag = (s, ...v) => s.raw.join('|') + v.join(); console.log(tag`a${1}\n${2}b`, `multi
line ${`nested ${1 + 1}`}`); const same = () => (s => s)`x`; console.log(same() === same(), Object.isFrozen(same()));
// Getters, setters, computed, shorthand
const key = 'dyn'; const obj = { [key + 1]: 1, get v() { return this._v * 2 }, set v(x) { this._v = x }, m() { return super.toString === Object.prototype.toString }, async am() { }, *gen() { yield 1 }, 'quoted-key': 1, 42: 'n', __proto__: { inherited: 1 } };
obj.v = 4; console.log(obj.v, obj.m(), obj.inherited, obj, Object.keys(obj));
// Comma, void, in, instanceof, exponent assignment
let e2 = (1, 2, 3); e2 **= 2; console.log(e2, void 0, 'a' in { a: 1 }, 0 in [1], 1 in [1], [] instanceof Array, [] instanceof Object, Object(1) instanceof Number);
// Numeric edge cases
console.log(0.1 + 0.2, 1e21, 1e-7, 123456789012345680000, 1 / 3, 100, 1e100, -1e-100, 5e-324, 1.7976931348623157e308, 2 ** 53, 0xff, 0b11, 0o17, 1_000_000, .5, 5., 0.000001, 1e300 * 1e10);
console.log(2147483647 + 1, -2147483648 - 1, 2147483647 * 2, 65536 * 65536, 0 * -1, -0 + 0, 5 % -3, -5 % 3, 5.5 % 2, 1 % 0, 0 / 0);
let i32 = 2147483647; i32++; let neg = -2147483648; neg--; console.log(i32, neg, -(-2147483648), Math.abs(-2147483648), 3 * 0.1);
console.log([1, 2, 3].at(-1), 'abc'.at(-1), [3, 1, 2].toSorted(), Object.groupBy([1, 2, 3], x => x % 2 ? 'odd' : 'even'));
// this binding
const self = { n: 1, f() { return this?.n }, a: () => typeof this, g() { return [1].map(() => this.n) } }; const { f } = self; console.log(self.f(), f(), self.g(), (0, self.f)(), self.f.call({ n: 5 }), self.f.bind({ n: 6 })());
// Function properties
function named(a, b = 1, c) { } console.log(named.length, named.name, (() => { }).name, (function () { }).name, named.bind().name, Object.getOwnPropertyNames(named).sort().join());
console.log((class { static x = 1; static m() { } }).m.name, new Function('a', 'b', 'return a + b')(1, 2), new Function('return typeof this')());
// getter on prototype chain, shadowing, freeze
const proto = { get p() { return this.q ?? 'none' }, w: 1 }; const child = Object.create(proto, { q: { value: 'own', enumerable: false } }); console.log(child.p, child.w, t(() => { child.q = 1 }).slice(0, 9), t(() => { child.p = 1 }).slice(0, 9), child);
const fr = Object.freeze({ a: 1, n: { b: 1 } }); console.log(t(() => { fr.a = 2 }).slice(0, 49), t(() => { fr.z = 2 }), t(() => { delete fr.a }), (fr.n.b = 2, fr.n.b), Object.isFrozen(fr));
// Exceptions
class MyErr extends TypeError { constructor(m, extra) { super(m, { cause: extra }); this.name = 'MyErr' } } const me = t(() => { throw new MyErr('boom', 7) }); console.log(me); try { throw new MyErr('x', 7) } catch (e) { console.log(e instanceof MyErr, e instanceof TypeError, e instanceof Error, e.cause, e.name, String(e), Object.prototype.toString.call(e)) }
try { try { throw 1 } finally { log.push('inner') } } catch (e) { console.log(e, log.at(-1)) } try { null.foo } catch { console.log('optional binding') }
const depth = (n) => { try { return depth(n + 1) } catch (e) { return e instanceof RangeError } }; console.log(depth(0));
// eval order
const order = []; const w = (n, v) => (order.push(n), v); const target = { }; (w('obj', target))[w('key', 'k')] = w('val', 1); w('a', 1) + w('b', 2) * w('c', 3); w('f', (...a) => a)(w('x', 1), w('y', 2)); console.log(order.join());
let ev = 1; ev += (ev = 5, 10); console.log(ev); let ar = [1, 2, 3], ix = 0; ar[ix++] = ar[ix++] + 10; console.log(ar, ix); let v1 = 1; console.log(v1++ + v1++, v1, v1-- - --v1, v1);
var undefinedShadow = (function (undefined) { return undefined })(3); console.log(undefinedShadow);
console.log(((a, b) => { a = 10; return [a, b] })(1, 2), (function (a) { a = 5; return arguments[0] })(1));
if (true) { function blockFn() { return 'block' } console.log(blockFn()) }
console.log([..."a\u{1F600}b"].length, "\u{1F600}".length, '\x41\u0042');

// The register of a temporary value must be free again before the next argument.
{
  const show = (...a) => console.log(JSON.stringify(a));
  (function (e, n) { show(1, n = n || 5, 7); })();
  (function (e, n) { show(1, n = e && 5, 7, e = n ?? 1, 9); })(0, 3);
  (function (e, n) { show([n, n = n || 8, n], { a: n, b: n = n && 7, c: n }); })(0, 3);
  function T(...a) { this.a = a; }
  (function (e, n) { show(new T(1, n = n || { x: 1 }, this, 9)); }).call(3);
  let x;
  (function (n) { show(x = n || 4, x = x && 2, n = x); })(3);
}

// Far indices do not need room for everything before them.
{
  const o = {}, a = [];
  for (let i = 1; i < 2 ** 31; i *= 2) o[i] = a[i] = i;
  console.log(Object.keys(o).length, a.length);
  (function () { arguments[1e9] = 1; console.log(Object.keys(arguments).join(), arguments.length); })(1);
}

// Changed iterators are used.
{
  const a = [1, 2, 3], old = Array.prototype[Symbol.iterator], next = Object.getPrototypeOf([][Symbol.iterator]());
  const show = () => { const [x] = a; const out = [...a]; for (const y of a) out.push(y); return [x, out.length, Math.max(...a), new Set(a).size].join(); };
  const step = next.next, results = [show()];
  for (const f of [function* () { yield 9; }, old]) { Array.prototype[Symbol.iterator] = f; results.push(show()); }
  let n = 0;
  next.next = function () { n++; return step.call(this); };
  results.push(show(), n > 5);
  next.next = step;
  results.push(show());
  console.log(results.join(' '));
  const exec = RegExp.prototype.exec, r = [/a/.test('a')];
  RegExp.prototype.exec = () => null;
  r.push(/a/.test('a'), 'a'.replace(/a/, 'b'));
  RegExp.prototype.exec = exec;
  r.push(/a/.test('a'), 'a'.replace(/a/, 'b'));
  console.log(r.join());
}

{
  // Iterators whose methods or prototypes are not the original ones.
  const show = (name, f) => { let r; try { r = JSON.stringify(f()); } catch (e) { r = e.constructor.name; } console.log(name, r); };
  const plain = () => ({ i: 0, next() { return { done: this.i > 2, value: this.i++ }; } });
  show('wrapped', () => [...Iterator.from(plain())]);
  show('wrapped map', () => Iterator.from(plain()).map((x) => x * 2).toArray());
  function* g() { try { yield 1; yield 2; } finally { log.push('end'); } }
  let log = [];
  show('own prototype', () => {
    function* h() { yield 1; }
    h.prototype.next = () => ({ done: log.push('n') > 3, value: 9 });
    return [[...h()], log.splice(0)];
  });
  show('own iterator', () => {
    function* h() { yield 1; }
    h.prototype[Symbol.iterator] = () => [7, 8][Symbol.iterator]();
    return [...h()];
  });
  show('own return', () => {
    function* h() { try { yield 1; } finally { log.push('end'); } }
    h.prototype.return = () => { log.push('mine'); return {}; };
    for (const x of h()) break;
    return log.splice(0);
  });
  show('other prototype', () => {
    const it = [1, 2][Symbol.iterator]();
    Object.setPrototypeOf(it, { __proto__: Object.getPrototypeOf(it), next: () => ({ done: true }) });
    return [...it];
  });
  show('no prototype', () => { const it = new Map([[1, 2]]).entries(); Object.setPrototypeOf(it, null); return [...it]; });
  show('generator without prototype', () => { const it = g(); Object.setPrototypeOf(it, null); return [...it]; });
  show('arguments', () => (function () { arguments[Symbol.iterator] = () => 'xy'[Symbol.iterator](); return [...arguments]; })(1, 2));
  show('arguments without', () => (function () { delete arguments[Symbol.iterator]; return [...arguments]; })(1, 2));
  const replace = (o, k, v, f) => {
    const d = Object.getOwnPropertyDescriptor(o, k);
    Object.defineProperty(o, k, { value: v, configurable: true, writable: true });
    try { return f(); } finally { if (d) Object.defineProperty(o, k, d); else delete o[k]; }
  };
  const once = () => { let n = 0; return function () { return { done: n++ > 0, value: 'once' }; }; };
  const of = (it) => Object.getPrototypeOf(it), all = Iterator.prototype;
  const kinds = { array: () => [1, 2].values(), map: () => new Map([[1, 2]]).keys(), set: () => new Set([5]).values(), string: () => 'ab'[Symbol.iterator](),
    regexp: () => 'ab'.matchAll(/./g).map(String), matches: () => 'ab'.matchAll(/./g), helper: () => [1].values().map((x) => x + 1), generator: () => g(), wrap: () => Iterator.from(plain()) };
  for (const [name, make] of Object.entries(kinds)) {
    const p = name === 'generator' ? of(of(make())) : of(make());
    show(name + ' next', () => replace(p, 'next', once(), () => [...make()]));
    show(name + ' iterator', () => replace(p, Symbol.iterator, () => [3].values(), () => [...make()]));
    show(name + ' return', () => replace(p, 'return', () => { log.push('ret'); return {}; }, () => { for (const x of make()) break; return log.splice(0); }));
    show(name + ' all iterator', () => replace(all, Symbol.iterator, () => [3].values(), () => { try { return [...make()]; } catch (e) { return e.constructor.name; } }));
    show(name + ' as before', () => [...make()].length);
  }
  show('typed', () => replace(Uint8Array.prototype, Symbol.iterator, () => [3].values(), () => [...new Uint8Array(2)]));
  show('subclass', () => { class A extends Array { *[Symbol.iterator]() { yield 'a'; } } return [...A.of(1, 2)]; });
  show('destructured', () => { const [a] = g(); return [a, log.splice(0)]; });
}
