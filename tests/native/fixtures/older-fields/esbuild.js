// Compiled by esbuild with --target=es2021, except the last two classes.
var __defProp = Object.defineProperty;
var __typeError = (msg) => {
  throw TypeError(msg);
};
var __defNormalProp = (obj, key, value) => key in obj ? __defProp(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;
var __publicField = (obj, key, value) => __defNormalProp(obj, typeof key !== "symbol" ? key + "" : key, value);
var __accessCheck = (obj, member, msg) => member.has(obj) || __typeError("Cannot " + msg);
var __privateIn = (member, obj) => Object(obj) !== obj ? __typeError('Cannot use the "in" operator on this value') : member.has(obj);
var __privateGet = (obj, member, getter) => (__accessCheck(obj, member, "read from private field"), getter ? getter.call(obj) : member.get(obj));
var __privateAdd = (obj, member, value) => member.has(obj) ? __typeError("Cannot add the same private member more than once") : member instanceof WeakSet ? member.add(obj) : member.set(obj, value);
var __privateSet = (obj, member, value, setter) => (__accessCheck(obj, member, "write to private field"), setter ? setter.call(obj, value) : member.set(obj, value), value);
var __privateMethod = (obj, member, method) => (__accessCheck(obj, member, "access private method"), method);
var __privateWrapper = (obj, member, setter, getter) => ({
  set _(value) {
    __privateSet(obj, member, value, setter);
  },
  get _() {
    return __privateGet(obj, member, getter);
  }
});
var _made, _total, _seen, _Meter_instances, double_get, double_set, inc_fn, _Meter_static, hid_fn;
class Meter {
  constructor() {
    __privateAdd(this, _Meter_instances);
    __privateAdd(this, _total, 0);
    __privateAdd(this, _seen);
    __publicField(this, "b", __privateGet(this, _total) + 1);
    __publicField(this, "handle", () => this.b);
    __publicField(this, "unset");
    __privateSet(this, _total, 5);
    __privateWrapper(Meter, _made)._++;
  }
  static made() {
    return __privateGet(this, _made);
  }
  same(o) {
    return __privateIn(_total, o) && __privateIn(_Meter_instances, o);
  }
  run(o) {
    var _a;
    __privateMethod(_a = __privateMethod(this, _Meter_instances, inc_fn).call(this, 1), _Meter_instances, inc_fn).call(_a, 2);
    __privateSet(o, _Meter_instances, 8, double_set);
    __privateWrapper(this, _total)._ += 2;
    return __privateGet(this, _Meter_instances, double_get) + __privateMethod(Meter, _Meter_static, hid_fn).call(Meter, 1);
  }
}
_made = new WeakMap();
_total = new WeakMap();
_seen = new WeakMap();
_Meter_instances = new WeakSet();
double_get = function() {
  return __privateGet(this, _total) * 2;
};
double_set = function(v) {
  __privateSet(this, _total, v / 2);
};
inc_fn = function(by) {
  __privateSet(this, _total, __privateGet(this, _total) + by);
  return this;
};
_Meter_static = new WeakSet();
hid_fn = function(x) {
  return x;
};
__privateAdd(Meter, _Meter_static);
__privateAdd(Meter, _made, 0);
__publicField(Meter, "size", 3);
// These stay as they are: the map is used in other ways, and the property isn't like a field's.
var _cache;
class Plain {
  constructor(entries) {
    _cache.set(this, new Map());
    Object.defineProperty(this, "hidden", { value: 1, writable: true });
    this.entries = entries;
    __publicField(this, "last", "later");
  }
  read(name) {
    this.hidden++;
    return this.entries[name];
  }
  cached(name) {
    const cache = _cache.get(this);
    const known = cache.has(name);
    cache.set(name, this.read(name));
    return `${known} ${this.hidden}`;
  }
}
_cache = new WeakMap();
// Here the fields aren't in one place.
class Either extends Plain {
  constructor(first) {
    if (first) {
      super(1);
      __publicField(this, "order", ["first"]);
    } else {
      super(2);
      __publicField(this, "order", ["second"]);
    }
    this.last = this.order[0];
  }
}
export { Either, Meter, Plain };
