const own = { hidden: 1 };
const seen = 2;
module.exports = { ...own, seen, ...require('./object.cjs'), method() {}, after: 3 };
