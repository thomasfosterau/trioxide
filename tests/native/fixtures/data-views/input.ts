function hash(bytes: Uint8Array): string {
	let hash = 0;
	const words = bytes.byteLength >> 2;
	const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
	for (let i = 0; i < words; i += 1) {
		hash = mix(hash, view.getInt32(i * 4, true));
	}
	return (hash >>> 0).toString(36);
}

function mix(hash: number, word: number): number {
	word = Math.imul(word, 0xcc9e2d51);
	word = (word << 15) | (word >>> 17);
	hash ^= Math.imul(word, 461845907);
	hash = (hash << 13) | (hash >>> 19);
	return (Math.imul(hash, 5) + 0xe6546b64) | 0;
}

function attempt(run: () => unknown): unknown {
	try {
		return run();
	} catch (error) {
		return String(error);
	}
}

export function main(): void {
	const out: unknown[] = [];
	const bytes = new Uint8Array(24);
	for (let i = 0; i < bytes.length; i += 1) bytes[i] = 255 - i * 9;
	out.push(hash(bytes), hash(bytes.subarray(4)));

	const view = new DataView(bytes.buffer, 1);
	out.push(view.getInt8(0), view.getUint8(0), view.getInt16(1), view.getInt16(1, true));
	out.push(view.getUint16(1), view.getUint16(1, true), view.getInt32(2), view.getUint32(2, true));
	out.push(view.getFloat32(3), view.getFloat32(3, true), view.getFloat64(4), view.getFloat64(4, true));
	view.setFloat64(8, -0);
	view.setFloat32(0, NaN);
	out.push(Object.is(view.getFloat64(8), -0), view.getFloat32(0));
	// Sums past the range of the elements.
	view.setUint32(0, 0xffffffff);
	out.push(view.getUint32(0) + view.getUint32(0), view.getUint32(0) * -1, -view.getInt8(4));

	// Indexes that aren't whole numbers, and those outside.
	const text: string | number = out.length > 3 ? '2' : 2;
	out.push(view.getUint8(1.9), view.getUint8(NaN), view.getInt16(-0.5), view.getUint8(text as number));
	out.push(attempt(() => view.getInt32(20)), attempt(() => view.getInt32(-1)));
	out.push(attempt(() => view.getInt32(Infinity, true)), attempt(() => view.getUint8(23)));
	const flag = out.length as unknown as boolean;
	out.push(view.getUint16(5, flag));

	// One with methods of its own.
	const other = new DataView(new ArrayBuffer(8));
	other.getUint8 = (index) => index + 7;
	out.push(other.getUint8(3));
	for (const it of out) console.log(it);
}
