'use strict';
const main = require('./main');
exports.early = main.total;
exports.isSame = (other) => other === main;
exports.isMain = require.main === require.cache[require.resolve('./main')];
exports.late = () => require('./main.js');
