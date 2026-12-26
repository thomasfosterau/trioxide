// Loops over the bytes of a `DataView`, some of which call functions.
function mix(hash: number, word: number): number {
	word = Math.imul(word, 0xcc9e2d51);
	word = (word << 15) | (word >>> 17);
	return (Math.imul(hash ^ word, 5) + 0xe6546b64) | 0;
}

function hash(bytes: Uint8Array): number {
	const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
	const words = bytes.byteLength >> 2;
	let hash = 0;
	for (let i = 0; i < words; i += 1) hash = mix(hash, view.getInt32(i * 4, true));
	for (let i = words * 4; i < bytes.length; i += 1) hash = mix(hash, bytes[i]);
	return hash >>> 0;
}

function collatz(value: number, steps: number): number {
	return value < 2 ? steps : collatz(value % 2 ? value * 3 + 1 : value / 2, steps + 1);
}

function floats(buffer: ArrayBuffer): string {
	const view = new DataView(buffer);
	const length = buffer.byteLength;
	let [sum, text, steps] = [0, '', 0];
	for (let at = 0; at + 8 <= length; at += 8) {
		sum += view.getFloat64(at) + view.getFloat32(at + 4, true) + view.getInt16(at + 1, at > 8);
		text += view.getUint32(at) + ',';
		steps += collatz(view.getUint8(at) + 1, 0);
	}
	return `${sum} ${text} ${steps}`;
}

// Writes what the view reads.
function shift(bytes: Uint8Array): number {
	const view = new DataView(bytes.buffer, bytes.byteOffset);
	let last = 0;
	for (let i = 0; i + 1 < bytes.length; i += 1) {
		bytes[i + 1] = view.getUint8(i) + 3;
		last = view.getUint16(i);
	}
	return last;
}

function attempt(run: () => unknown): string {
	try {
		return String(run());
	} catch (error) {
		return String(error);
	}
}

function past(view: DataView, end: number): number {
	const own = new DataView(view.buffer, view.byteOffset);
	let sum = 0;
	for (let i = -0; i < end; i += 1) sum += own.getInt16(i);
	return sum;
}

let taken: ArrayBuffer | undefined;
function take(buffer: ArrayBuffer, i: number): number {
	if (i === 2) taken = structuredClone(buffer, { transfer: [buffer] });
	return i;
}

// A function in the loop detaches the buffer.
function detached(): number {
	const buffer = new ArrayBuffer(16);
	const view = new DataView(buffer);
	const bytes = new Uint8Array(buffer);
	let sum = 0;
	for (let i = 0; i < 4; i += 1) sum += take(buffer, i) + (bytes[i] ?? 100) + view.getUint8(i);
	return sum;
}

// A function in the loop puts another array in the variable.
let current = new Uint8Array([1, 2, 3, 4]);
function next(i: number): number {
	if (i === 1) current = new Uint8Array([10, 20, 30]);
	return i;
}
function replaced(): number {
	let sum = 0;
	for (let i = 0; i < 4; i += 1) sum += next(i) * 100 + (current[i] ?? 1000);
	return sum;
}

// A method of the program's own detaches the buffer that others show.
function own(): string {
	const buffer = new ArrayBuffer(8);
	const bytes = new Uint8Array(buffer).fill(1);
	const view = new DataView(buffer);
	const other = new DataView(new ArrayBuffer(8));
	other.getUint8 = (i) => take(buffer, i);
	let text = '';
	for (let i = 0; i < 4; i += 1) text += `${other.getUint8(i)}${bytes[i]}${view.getUint8(i)} `;
	return text;
}

function resized(): string {
	const buffer = new ArrayBuffer(4, { maxByteLength: 16 });
	const view = new DataView(buffer);
	const count = (): number => {
		let sum = 0;
		for (let i = 0; i < buffer.byteLength; i += 1) sum += view.getUint8(i) + 1;
		return sum;
	};
	const before = count();
	buffer.resize(12);
	const after = count();
	const fixed = new DataView(buffer, 8, 4);
	buffer.resize(6);
	return `${before} ${after} ${attempt(() => {
		let sum = 0;
		for (let i = 0; i < 4; i += 1) sum += fixed.getUint8(i);
		return sum;
	})}`;
}

function shared(): number {
	const buffer = new SharedArrayBuffer(8);
	new Uint8Array(buffer).fill(3);
	const view = new DataView(buffer);
	let sum = 0;
	for (let i = 0; i < 8; i += 1) sum = mix(sum, view.getUint8(i));
	return sum;
}

export function main(): void {
	const bytes = new Uint8Array(43);
	for (let i = 0; i < bytes.length; i += 1) bytes[i] = 255 - i * 9;
	console.log(hash(bytes), hash(bytes.subarray(3)), hash(new Uint8Array(0)));
	console.log(floats(bytes.slice(0, 40).buffer));
	console.log(shift(bytes.subarray(5, 20)), bytes.join());
	const view = new DataView(bytes.buffer, 30);
	console.log(past(view, 12), attempt(() => past(view, 13)));
	console.log(attempt(detached), taken?.byteLength);
	console.log(replaced(), attempt(own), resized(), shared());
}
