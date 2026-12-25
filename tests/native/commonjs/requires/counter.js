let count = 0;
console.log('counter runs');
exports.next = () => ++count;
exports.parent = module.parent;
