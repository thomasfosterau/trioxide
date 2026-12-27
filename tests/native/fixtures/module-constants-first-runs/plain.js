// Each statement at the top reads a variable before it has a value, in another way.

export const before = [];

class R0 { read() { return V0; } }
const r0 = new R0();
before.push(r0.read());

class R1 { get got() { return V1; } }
const r1 = new R1();
before.push(r1.got);

class R2 { set put(value) { this.seen = V2; } }
const r2 = new R2();
r2.put = 1;
before.push(r2.seen);

const r3 = { toString: () => `text ${V3}` };
before.push(`${r3}`);

const r4 = { valueOf: () => (V4 === undefined ? 1 : 2) };
before.push(r4 * 2);

const r5 = { [Symbol.toPrimitive]: () => String(V5) };
before.push(r5 + '!');

const r6 = {
  *[Symbol.iterator]() {
    yield V6;
  },
};
before.push(...r6);

class R7 { static make() { return V7; } }
before.push(R7.make());

class R8 { constructor() { this.seen = V8; } }
before.push(new R8().seen);

class R9 { field = V9; }
class S9 extends R9 {}
before.push(new S9().field);

class R10 { static field = V10; }
before.push(R10.field);

const r11 = () => V11;
before.push([1].map(r11)[0]);

const r12 = () => V12;
before.push('x'.replace(/x/, r12));

const r13 = () => V13;
before.push(r13.call(null), r13.apply(null, []), r13.bind(null)());

function r14(first, second = V14) {
  return second;
}
before.push(r14(1));

const r15 = [2, 1];
r15.sort((a, b) => (before.push(V15), a - b));

const r16 = { toJSON: () => String(V16) };
before.push(JSON.stringify({ it: r16 }));

const r17 = { [Symbol.hasInstance]: () => (before.push(V17), true) };
before.push(1 instanceof r17);

const r18 = new Proxy({}, { get: () => V18, has: () => (before.push(V18), true) });
before.push(r18.any, 'any' in r18);

function r19() {
  return V19;
}
const t19 = { inner: { r19 } };
before.push(t19.inner.r19());

function r20() {
  return V20;
}
const n20 = 'r20';
const t20 = { r20 };
before.push(t20[n20]());

function r21(it) {
  return it();
}
before.push(r21(() => V21));

function r22() {
  return () => V22;
}
before.push(r22()());

function* r23() {
  yield V23;
}
for (const it of r23()) before.push(it);

const r24 = Object.defineProperty({}, 'it', { get: () => V24 });
before.push(r24.it);

const r25 = { get it() { return V25; } };
{
  const { it } = r25;
  before.push(it);
}

const r26 = { get it() { return V26; } };
before.push({ ...r26 }.it);

const r27 = (texts) => texts[0] + V27;
before.push(r27`t`);

let r28 = () => 0;
r28 = () => V28;
before.push(r28());

class R29 { read() { return this.inner(); } inner() { return 0; } }
class S29 extends R29 { inner() { return V29; } }
before.push(new S29().read());

class R30 { read() { return 0; } }
R30.prototype.read = () => V30;
before.push(new R30().read());

function r31() {
  before.push(V31);
}
if (before.length > 0) r31();

function r32(count) {
  return count === 0 ? V32 : r32(count - 1);
}
before.push(r32(3));

const r33 = new Map([['it', () => V33]]);
before.push(r33.get('it')());

function r34() {
  return V34;
}
before.push(typeof r34() === 'undefined' ? r34() : 0);

const r35 = [() => V35];
for (const it of r35) before.push(it());

const r36 = { get ['i' + 't']() { return V36; } };
before.push(Object.values(r36)[0]);

const r37 = { toString() { return String(V37); } };
before.push({ undefined: 'key' }[r37]);

const r38 = { toString() { return String(V38); } };
before.push([r38, 1].join('+'));

var V0 = 0;
var V1 = 1;
var V2 = 2;
var V3 = 3;
var V4 = 4;
var V5 = 5;
var V6 = 6;
var V7 = 7;
var V8 = 8;
var V9 = 9;
var V10 = 10;
var V11 = 11;
var V12 = 12;
var V13 = 13;
var V14 = 14;
var V15 = 15;
var V16 = 16;
var V17 = 17;
var V18 = 18;
var V19 = 19;
var V20 = 20;
var V21 = 21;
var V22 = 22;
var V23 = 23;
var V24 = 24;
var V25 = 25;
var V26 = 26;
var V27 = 27;
var V28 = 28;
var V29 = 29;
var V30 = 30;
var V31 = 31;
var V32 = 32;
var V33 = 33;
var V34 = 34;
var V35 = 35;
var V36 = 36;
var V37 = 37;
var V38 = 38;

export const after = () =>
  [
    V0,
    V1,
    V2,
    V3,
    V4,
    V5,
    V6,
    V7,
    V8,
    V9,
    V10,
    V11,
    V12,
    V13,
    V14,
    V15,
    V16,
    V17,
    V18,
    V19,
    V20,
    V21,
    V22,
    V23,
    V24,
    V25,
    V26,
    V27,
    V28,
    V29,
    V30,
    V31,
    V32,
    V33,
    V34,
    V35,
    V36,
    V37,
    V38,
  ].join();
