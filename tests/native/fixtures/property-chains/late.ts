// Values of another module, one of which it assigns later.
export const settled: any = { inner: { value: 1, list: [{ name: 'a' }, { name: 'b' }] } };
export let current: any = { inner: { value: 1 } };

export function replaceCurrent(value: number): any {
	const old = current;
	current = { inner: { value } };
	return old.inner;
}
