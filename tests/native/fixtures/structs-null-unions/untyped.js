// A text or null that goes to a function which takes anything, as in React's `createElement`.
export function maker(seen) {
  var count = 0;
  function element(type, key, props) {
    count++;
    if (key === seen) return { kind: 1, type: type, key: key, ref: count, props: props };
    var ref = props.ref;
    return { kind: 2, type: type, key: key, ref: void 0 !== ref ? ref : null, props: props };
  }
  function clone(it) {
    return element(it.type, seen, it.props);
  }
  return {
    clone: clone,
    make: function (type, given) {
      var name, props = {}, key = null;
      if (null != given)
        for (name in (void 0 !== given.key && (key = "" + given.key), given)) props[name] = given[name];
      return element(type, key, props);
    },
  };
}
