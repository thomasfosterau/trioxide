// Compiled by TypeScript with --target es2021 --useDefineForClassFields.
var __classPrivateFieldGet = (this && this.__classPrivateFieldGet) || function (receiver, state, kind, f) {
    if (kind === "a" && !f) throw new TypeError("Private accessor was defined without a getter");
    if (typeof state === "function" ? receiver !== state || !f : !state.has(receiver)) throw new TypeError("Cannot read private member from an object whose class did not declare it");
    return kind === "m" ? f : kind === "a" ? f.call(receiver) : f ? f.value : state.get(receiver);
};
var __classPrivateFieldSet = (this && this.__classPrivateFieldSet) || function (receiver, state, value, kind, f) {
    if (kind === "m") throw new TypeError("Private method is not writable");
    if (kind === "a" && !f) throw new TypeError("Private accessor was defined without a setter");
    if (typeof state === "function" ? receiver !== state || !f : !state.has(receiver)) throw new TypeError("Cannot write private member to an object whose class did not declare it");
    return (kind === "a" ? f.call(receiver, value) : f ? f.value = value : state.set(receiver, value)), value;
};
var __classPrivateFieldIn = (this && this.__classPrivateFieldIn) || function(state, receiver) {
    if (receiver === null || (typeof receiver !== "object" && typeof receiver !== "function")) throw new TypeError("Cannot use 'in' operator on non-object");
    return typeof state === "function" ? receiver === state : state.has(receiver);
};
var _Queue_instances, _a, _Queue_limit, _Queue_items, _Queue_removed, _Queue_isEmpty_get, _Queue_add, _Queue_never, _Named_items, _Late_x, _Secretive_secret, _Temperature_instances, _b, _Temperature_celsius, _Temperature_kelvin_set, _Temperature_kelvin_get, _Temperature_parse;
export class Queue {
    constructor(name, step = 1) {
        _Queue_instances.add(this);
        Object.defineProperty(this, "name", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: name
        });
        Object.defineProperty(this, "step", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: step
        });
        Object.defineProperty(this, "size", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: 0
        });
        Object.defineProperty(this, "hidden", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: void 0
        });
        Object.defineProperty(this, "describe", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: () => `${this.name} has ${this.size}`
        });
        _Queue_items.set(this, []);
        _Queue_removed.set(this, 0);
        _a.made += this.step;
        _a.last = name;
    }
    push(...items) {
        for (const item of items)
            __classPrivateFieldGet(this, _Queue_instances, "m", _Queue_add).call(this, item);
        return this;
    }
    shift() {
        var _c;
        if (__classPrivateFieldGet(this, _Queue_instances, "a", _Queue_isEmpty_get))
            return undefined;
        this.size--;
        __classPrivateFieldSet(this, _Queue_removed, (_c = __classPrivateFieldGet(this, _Queue_removed, "f"), _c++, _c), "f");
        return __classPrivateFieldGet(this, _Queue_items, "f").shift();
    }
    get removed() { return __classPrivateFieldGet(this, _Queue_removed, "f"); }
    isFull() { return __classPrivateFieldGet(this, _Queue_items, "f").length >= __classPrivateFieldGet(_a, _a, "f", _Queue_limit); }
    is(other) { return __classPrivateFieldIn(_Queue_items, other); }
    swap(other) { var _c; _c = this, [({ set value(_d) { __classPrivateFieldSet(_c, _Queue_items, _d, "f"); } }).value, ({ set value(_d) { __classPrivateFieldSet(other, _Queue_items, _d, "f"); } }).value] = [__classPrivateFieldGet(other, _Queue_items, "f"), __classPrivateFieldGet(this, _Queue_items, "f")]; }
    counts() { var _c, _d, _e, _f, _g, _h; return [(__classPrivateFieldSet(this, _Queue_removed, (_d = __classPrivateFieldGet(this, _Queue_removed, "f"), _c = _d++, _d), "f"), _c), __classPrivateFieldSet(this, _Queue_removed, (_e = __classPrivateFieldGet(this, _Queue_removed, "f"), ++_e), "f"), (__classPrivateFieldSet(this, _Queue_removed, (_g = __classPrivateFieldGet(this, _Queue_removed, "f"), _f = _g--, _g), "f"), _f), (__classPrivateFieldSet(this, _Queue_removed, __classPrivateFieldGet(this, _Queue_removed, "f") + 2, "f")), __classPrivateFieldSet(this, _Queue_removed, (_h = __classPrivateFieldGet(this, _Queue_removed, "f"), --_h), "f")]; }
    static of(...names) { return names.map((name) => new _a(name, 2)); }
}
_a = Queue, _Queue_items = new WeakMap(), _Queue_removed = new WeakMap(), _Queue_instances = new WeakSet(), _Queue_isEmpty_get = function _Queue_isEmpty_get() { return __classPrivateFieldGet(this, _Queue_items, "f").length === 0; }, _Queue_add = function _Queue_add(item) { __classPrivateFieldGet(this, _Queue_items, "f").push(item); this.size++; return this; }, _Queue_never = function _Queue_never() { __classPrivateFieldSet(this, _Queue_items, [], "f"); };
Object.defineProperty(Queue, "made", {
    enumerable: true,
    configurable: true,
    writable: true,
    value: 0
});
_Queue_limit = { value: 3 };
export class Named extends Queue {
    constructor() {
        super(...arguments);
        Object.defineProperty(this, "size", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: 10
        });
        Object.defineProperty(this, "label", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: `${this.name}!`
        });
        // The same private name as in the class above.
        _Named_items.set(this, "own");
    }
    own() { return __classPrivateFieldGet(this, _Named_items, "f"); }
}
_Named_items = new WeakMap();
class Guarded {
    constructor() {
        Object.defineProperty(this, "seen", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: []
        });
    }
    set level(it) { this.seen.push(`level ${it}`); }
}
export class Defined extends Guarded {
    constructor() {
        super(...arguments);
        // Defines a property, so the setter isn't called.
        // @ts-expect-error
        Object.defineProperty(this, "level", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: 5
        });
    }
}
export class Late extends Guarded {
    constructor(level) {
        super();
        Object.defineProperty(this, "after", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: 1
        });
        _Late_x.set(this, 2);
        this.level = level;
    }
    x() { return __classPrivateFieldGet(this, _Late_x, "f"); }
}
_Late_x = new WeakMap();
/** Makes a class with a class in it. */
export function nested(start) {
    var _Outer_value;
    class Outer {
        constructor() {
            _Outer_value.set(this, start);
        }
        inner() {
            var _Inner_own;
            const outer = this;
            class Inner {
                constructor() {
                    _Inner_own.set(this, 1);
                }
                sum() { var _c, _d, _e; return __classPrivateFieldGet(this, _Inner_own, "f") + (__classPrivateFieldSet(_c = outer, _Outer_value, (_e = __classPrivateFieldGet(_c, _Outer_value, "f"), _d = _e++, _e), "f"), _d); }
            }
            _Inner_own = new WeakMap();
            return new Inner();
        }
        static is(it) { return typeof it === "object" && it !== null && __classPrivateFieldIn(_Outer_value, it); }
    }
    _Outer_value = new WeakMap();
    return Outer;
}
class Secretive {
    constructor() {
        Object.defineProperty(this, "count", {
            enumerable: true,
            configurable: true,
            writable: true,
            value: 1
        });
        _Secretive_secret.set(this, "s");
    }
    reveal() { return __classPrivateFieldGet(this, _Secretive_secret, "f") + this.count; }
}
_Secretive_secret = new WeakMap();
export default Secretive;
export class Temperature {
    constructor() {
        _Temperature_instances.add(this);
        _Temperature_celsius.set(this, 0);
    }
    heat(by) { __classPrivateFieldSet(this, _Temperature_instances, __classPrivateFieldGet(this, _Temperature_instances, "a", _Temperature_kelvin_get) + by, "a", _Temperature_kelvin_set); return __classPrivateFieldGet(this, _Temperature_instances, "a", _Temperature_kelvin_get); }
    static from(text) { const it = new _b(); __classPrivateFieldSet(it, _Temperature_celsius, __classPrivateFieldGet(_b, _b, "m", _Temperature_parse).call(_b, text), "f"); return it; }
}
_b = Temperature, _Temperature_celsius = new WeakMap(), _Temperature_instances = new WeakSet(), _Temperature_kelvin_set = function _Temperature_kelvin_set(it) { __classPrivateFieldSet(this, _Temperature_celsius, it - 273, "f"); }, _Temperature_kelvin_get = function _Temperature_kelvin_get() { return __classPrivateFieldGet(this, _Temperature_celsius, "f") + 273; }, _Temperature_parse = function _Temperature_parse(text) { return Number.parseFloat(text); };
