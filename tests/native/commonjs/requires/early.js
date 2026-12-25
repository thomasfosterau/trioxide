module.exports = (n) => n * 2;
if (module.exports(1) === 2) return;
module.exports = undefined;
