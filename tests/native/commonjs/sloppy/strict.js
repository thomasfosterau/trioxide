'use strict';

exports.self = function () {
  return this;
}.bind(undefined);
exports.arrows = function () {
  return (() => typeof this)();
}.bind(5);
exports.kind = function () {
  return typeof this;
};
exports.leak = function () {
  leakedStrictly = 1;
};
exports.assign = function (object) {
  object.a = 5;
};
exports.callee = function () {
  return arguments.callee;
};
exports.inBlock = function () {
  {
    function hidden() {}
  }
  return typeof hidden;
};
