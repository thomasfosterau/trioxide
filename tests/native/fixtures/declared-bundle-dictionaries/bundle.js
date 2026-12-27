// src/form.ts
var Form = class {
	metas;
	timers = {
		blur: 0,
		change: 0
	};
	listeners = [];
	state = {
		count: 0,
		open: false
	};
	constructor(saved) {
		this.metas = saved.metas;
	}
	set(field, touched) {
		this.metas[field] = { touched };
		this.state = {
			count: this.state.count + 1,
			open: touched
		};
		for (const listener of this.listeners) listener(this.state);
	}
	clear(field) {
		delete this.metas[field];
	}
	time(cause, at) {
		this.timers[cause] = at;
	}
};
function put(texts, key, text) {
	texts[(key + 1).trim()] = text;
	return put.toString();
}
export { Form, put };

//# sourceMappingURL=bundle.js.map