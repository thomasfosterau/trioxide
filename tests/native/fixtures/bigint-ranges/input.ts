// BigInts that Rust integers hold, and what happens around where they stop fitting.

const MASK64 = (1n << 64n) - 1n;
const PRIME = 0x100000001b3n;
let state = 42n;

function next(): bigint {
    state = (state + 0x9e3779b97f4a7c15n) & MASK64;
    let z = state;
    z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & MASK64;
    z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & MASK64;
    return z ^ (z >> 31n);
}

function fnv(text: string): bigint {
    let hash = 0xcbf29ce484222325n;
    for (let i = 0; i < text.length; i++) {
        hash ^= BigInt(text.charCodeAt(i));
        hash = BigInt.asUintN(64, hash * PRIME);
    }
    return hash;
}

function modpow(base: bigint, exponent: bigint, modulus: bigint): bigint {
    let result = 1n;
    base %= modulus;
    while (exponent > 0n) {
        if (exponent & 1n) result = (result * base) % modulus;
        base = (base * base) % modulus;
        exponent >>= 1n;
    }
    return result;
}

function gcd(a: bigint, b: bigint): bigint {
    while (b !== 0n) [a, b] = [b, a % b];
    return a;
}

function gcdWithTemporary(a: bigint, b: bigint): bigint {
    while (b) {
        const rest = a % b;
        a = b;
        b = rest;
    }
    return a;
}

function wrap(value: bigint) {
    return [
        BigInt.asUintN(64, value * value + 1n),
        BigInt.asIntN(64, value * value - 1n),
        BigInt.asUintN(63, -value),
        BigInt.asIntN(63, ~value * 3n),
        BigInt.asUintN(8, value << 3n),
        BigInt.asIntN(8, value << 3n),
        BigInt.asUintN(1, value),
        BigInt.asIntN(1, value),
        BigInt.asUintN(0, value),
        BigInt.asIntN(0, value),
        BigInt.asUintN(100, value * value),
        BigInt.asIntN(100, value * value),
        BigInt.asUintN(64, value << 64n),
        BigInt.asUintN(64, value << 70n),
        BigInt.asUintN(200, value),
        (value * value * value) & 0xffffffffffffffffn,
        (value - 5n) & 0xffn,
        (value | 0x55n) ^ (value & 0xaan),
    ].join(' ');
}

function operators(x: bigint, y: bigint) {
    const results: unknown[] = [x + y, x - y, x * y, x & y, x | y, x ^ y, -x, ~y, x < y, x <= y, x > y];
    results.push(x >= y, x === y, x !== y, x == y, x != y, !x, x ? 1 : 2, Number(x), `${x}`, String(y));
    results.push(y ? x / y : 'none', y ? x % y : 'none', typeof x, x >> 3n, x >> 200n, x << 3n);
    return results.join(' ');
}

class Counter {
    count = 0n;
    total = 0n;
    readonly step: bigint;
    constructor(step: bigint) {
        this.step = step;
    }
    add(times: number) {
        for (let i = 0; i < times; i++) {
            this.count++;
            this.total += this.step;
        }
        return this.count-- - 1n;
    }
    get average() {
        return this.total / this.count;
    }
}

function factorial(n: bigint): bigint {
    return n <= 1n ? 1n : n * factorial(n - 1n);
}

function fibonacci(count: number) {
    let [a, b] = [0n, 1n];
    let previous = 0n;
    let current = 1n;
    for (let i = 0; i < count; i++) {
        [a, b] = [b, a + b];
        const sum = previous + current;
        previous = current;
        current = sum;
    }
    return a === previous ? a : -1n;
}

function attempt(run: () => unknown) {
    try {
        return String(run());
    } catch (error) {
        return String(error);
    }
}

function divide(x: bigint, y: bigint) {
    return x / y;
}

function remainder(x: bigint, y: bigint) {
    return x % y;
}

function wide() {
    // Past each width while adding.
    let a = 0x7ffffffffffffff0n;
    let b = 0xfffffffffffffff0n;
    let c = -0x7ffffffffffffff0n;
    for (let i = 0n; i < 40n; i++) {
        a += 1n;
        b++;
        c -= i;
    }
    let product = 1n;
    for (let i = 0; i < 5; i++) product *= 0x7fffffffffffffffn;
    let shifted = 1n;
    for (let i = 0; i < 200; i++) shifted <<= 1n;
    let halved = 1n << 100n;
    let steps = 0;
    while (halved > 1n) {
        halved >>= 1n;
        steps++;
    }
    return [a, b, c, product, shifted, halved, steps].join(' ');
}

function shifts(x: bigint) {
    // Further than the integer has bits.
    const unsigned = BigInt.asUintN(64, x);
    const signed = BigInt.asIntN(64, x);
    const large = (1n << 126n) | unsigned;
    return [unsigned >> 113n, signed >> 64n, signed >> 113n, large, large >> 63n, unsigned << 62n, -signed >> 1n].join(' ');
}

function loops() {
    let up = 0n;
    for (let i = 5n; i <= 50n; i += 7n) up += i * i * i;
    let down = 0n;
    for (let i = 50n; i > -50n; i -= 9n) down = down * 3n + i;
    let last = 0n;
    for (let i = 0n; i < 10; i++) last = i;
    let squares = 0n;
    for (let i = 0n; i < 1000n; i++) squares += i * i;
    return [up, down, last, squares].join(' ');
}

function closures() {
    let total = 0n;
    const add = (value: bigint) => {
        total += value;
        return total;
    };
    for (let i = 0n; i < 5n; i++) add(i);
    const adders = [1n, 2n, 3n].map((value) => () => (total = BigInt.asIntN(32, total + value * 0x7fffffffn)));
    return adders.map((it) => it()).join(' ');
}

function order() {
    const log: string[] = [];
    const note = (name: string, value: bigint) => {
        log.push(name);
        return value;
    };
    let x = 3n;
    const sum = x + (x = 10n) * x + x++ - --x;
    const wrapped = BigInt.asUintN(64, note('a', 5n) * note('b', 7n) + note('c', -36n));
    return [sum, x, wrapped, log.join('')].join(' ');
}

function conversions() {
    const lengths = [BigInt('abc'.length), BigInt(-7), BigInt(2 ** 53), BigInt(true), BigInt('0x1f')];
    const big = 9007199254740993n;
    const numbers = [Number(big), Number(big * big), Number(-big), Number(MASK64), Number(BigInt.asIntN(64, MASK64))];
    const mixed = [big > 5, 5 < big, big == 9007199254740992, big > 1.5, big < NaN, 2n > '1', big === (1 as unknown)];
    return [...lengths, ...numbers, ...mixed, parseInt(big as unknown as string)].join(' ');
}

export function main(): string {
    const samples = [0n, 1n, -1n, 77n, -129n, 2n ** 31n, 2n ** 53n + 1n, 2n ** 62n, -(2n ** 62n) - 1n];
    samples.push(2n ** 63n - 1n, -(2n ** 63n), 2n ** 64n - 1n, 2n ** 64n, -(2n ** 65n), 2n ** 126n, 2n ** 130n);
    const lines = samples.map(wrap);
    for (const x of samples) for (const y of samples) lines.push(operators(x, y));
    // The same with ranges that are known.
    lines.push(wrap(9223372036854775807n), operators(-9223372036854775808n, -1n), operators(18446744073709551615n, 3n));
    const random: bigint[] = [];
    for (let i = 0; i < 5; i++) random.push(next());
    lines.push(random.join(' '), String(state), String(fnv('hello, wörld')));
    let primes = 0;
    for (let n = 3n; n < 200n; n += 2n) if (modpow(2n, n - 1n, n) === 1n) primes++;
    lines.push(String(primes), String(gcd(1071n * 7919n, 462n * 7919n)), String(gcdWithTemporary(2n ** 40n, 6n ** 20n)));
    const counter = new Counter(3037000500n);
    lines.push(String(counter.add(1000)), String(counter.average), JSON.stringify(Object.keys(counter)));
    lines.push(String(factorial(30n)), String(fibonacci(200)), wide(), shifts(-1n), shifts(1n << 63n), loops(), closures(), order(), conversions());
    lines.push(attempt(() => divide(5n, 0n)), attempt(() => remainder(5n, BigInt('abc'.length - 3))));
    lines.push(attempt(() => divide(-9223372036854775808n, -1n)), attempt(() => remainder(-9223372036854775808n, -1n)));
    lines.push(attempt(() => (5n as unknown as number) * 2), attempt(() => +(5n as unknown as number)));
    lines.push(attempt(() => BigInt.asUintN(64, 5 as unknown as bigint)), attempt(() => BigInt.asIntN(64, '12' as unknown as bigint)));
    return lines.join('\n');
}
