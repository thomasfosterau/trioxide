if (process.env.NEVER_SET) {
  module.exports = require('./object.cjs');
} else {
  module.exports = require('./assigned.cjs');
}
