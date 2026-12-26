// What Test262 expects of a host. Programs have no `eval`, so nothing here runs source text.
var $262 = (function () {
  var transfer = ArrayBuffer.prototype.transfer;
  function missing(name) {
    return function () {
      throw new Error("$262." + name + " is not supported");
    };
  }
  return {
    global: globalThis,
    detachArrayBuffer: function (buffer) {
      if (!buffer.detached) transfer.call(buffer);
      return null;
    },
    createRealm: missing("createRealm"),
    evalScript: missing("evalScript"),
    gc: missing("gc"),
    agent: {
      start: missing("agent.start"),
      broadcast: missing("agent.broadcast"),
      getReport: missing("agent.getReport"),
      sleep: missing("agent.sleep"),
      monotonicNow: missing("agent.monotonicNow"),
    },
  };
})();
