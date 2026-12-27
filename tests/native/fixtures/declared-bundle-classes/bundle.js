// src/other.ts
/** Another class of a bundle, whose name the bundler changes. */
var State = class {
	#count = 1;
	double() {
		return this.#count *= 2;
	}
};
function count(state) {
	return state.double() + state.double();
}
// src/renderer.js
/** @typedef {string | Renderer} Item */
var State$1 = class {
	#uid = 0;
	title = "";
	next() {
		return `s${++this.#uid}`;
	}
};
var Renderer = class Renderer {
	/** @type {Item[]} */
	#out = [];
	/** @type {Renderer | undefined} */
	#parent;
	/** @type {State} */
	global;
	/**
	* @param {State} global
	* @param {Renderer | undefined} [parent]
	*/
	constructor(global, parent) {
		this.global = global;
		this.#parent = parent;
	}
	/** @param {string} text */
	push(text) {
		this.#out.push(text);
	}
	/** @param {(renderer: Renderer) => void} fill */
	child(fill) {
		const child = new Renderer(this.global, this);
		this.#out.push(child);
		fill(child);
	}
	depth() {
		let depth = 0;
		let at = this.#parent;
		while (at) {
			depth += 1;
			at = at.#parent;
		}
		return depth;
	}
	/** @param {Renderer} other */
	static join(other) {
		let text = other.global.next();
		for (const item of other.#out) text += typeof item === "string" ? item : `(${Renderer.join(item)})`;
		return text;
	}
	/** @param {Renderer | null} other */
	static size(other) {
		return other === null ? -1 : other.#out.length + other.#out.length;
	}
};
// src/pages.js
/** @typedef {(renderer: Renderer, props: { name: string }) => void} Component */
/** @type {Component[]} */
const pages = [(renderer, props) => renderer.push(`hello ${props.name}`), (renderer, props) => {
	renderer.push("<");
	renderer.child((inner) => {
		inner.push(`${props.name} at ${inner.depth()}`);
		inner.child((last) => last.push(String(last.depth())));
	});
	renderer.push(">");
}];
/** @param {number} page @param {string} name */
function render(page, name) {
	const renderer = new Renderer(new State$1());
	pages[page](renderer, { name });
	return Renderer.join(renderer);
}
/** @param {any} value */
function sizes(value) {
	/** @type {Renderer} */
	const renderer = value;
	return Renderer.size(renderer) + Renderer.size(null);
}
/** Its type is a guess, and wrong. @param {unknown} value */
function guessed(value) {
	return typeof value.push;
}
export { State as Counter, Renderer, State$1 as State, count, guessed, render, sizes };

//# sourceMappingURL=bundle.js.map