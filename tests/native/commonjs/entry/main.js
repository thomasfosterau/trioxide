"use strict";
// The file that a program starts with, as TypeScript's compiler writes it. Its code is at the top
// of its module, where it still has what Node's wrapper gives.
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.total = void 0;
const node_path_1 = __importDefault(require("node:path"));
const print = console.log;
class Stack {
    constructor() {
        this.items = [];
        this.size = 0;
    }
    push(value) {
        this.items.push(value);
        this.size += 1;
        return this;
    }
    sum() {
        let sum = 0;
        for (const item of this.items) sum += item;
        return sum;
    }
}
class Named extends Stack {
    static made = 0;
    constructor(name) {
        super();
        this.name = name;
        Named.made++;
    }
    get label() {
        return `${this.name}: ${this.size}`;
    }
}
exports.total = new Stack().push(1).push(2).sum();
const named = new Named('numbers');
named.push(3).push(4);
print(named.label, named.sum(), Named.made);
print(this === exports, this === module.exports, (() => this === exports)(), module.loaded, module.id);
print(node_path_1.default.basename(__filename), node_path_1.default.basename(__dirname) !== '');
print(require.main === module, module.parent, module.children.length, process.mainModule === module);
const own = [function () { return this; }, () => arguments_()];
function arguments_() {
    return arguments.length;
}
print(own[0].call(5), own[1]());
print(Object.keys({ [`${typeof this}`]: 1 }), class { [typeof this]() {} }.prototype.object.name);
const back = require('./back');
print(back.early, back.isSame(exports), back.isMain, module.children.length);
module.exports = { replaced: true };
print(back.late(), this === exports, this === module.exports);
setImmediate(() => print(module.loaded, back.late()));
Promise.resolve().then(() => print('promise'));
process.nextTick(() => print('tick'));
if (require.main === module) print('main');
