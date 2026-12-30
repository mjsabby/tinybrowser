// Things Node 22 lacks or does differently; the expected output is written by hand.
console.log(/(?i:a)b/.test('Ab'), /(?i:a)b/.test('AB'), /(?<year>\d{4})|(?<year>\d\d)/.exec('99').groups.year, RegExp.escape('a.b(c)-1 x'));
console.log([1, 2, 3].values().map(x => x * 2).toArray(), Math.sumPrecise([0.1, 0.2, 0.3]), Iterator.concat([1], [2]).toArray());
const m = new Map(); console.log(m.getOrInsert('a', 1), m.getOrInsertComputed('b', k => k + '!'), m);
console.log(new Uint8Array([72, 105, 255]).toBase64(), Uint8Array.fromBase64('SGk='), new Uint8Array([1, 255]).toHex(), Uint8Array.fromHex('0aff'));
Promise.try(() => 5).then(v => console.log('try', v)); console.log(Error.isError(new TypeError()), Error.isError({}));
console.log([10, 1, 3].sort(), [3, 1, 2].toSorted((a, b) => b - a)); try { new Array(-1) } catch (e) { console.log(e.name) }
try { const a = []; while (true) a.push(new Array(1e6).fill(0)) } catch (e) { console.log(e.name, e.message) }
