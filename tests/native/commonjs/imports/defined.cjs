const source = { x: 1 };
Object.defineProperty(exports, '__esModule', { value: true });
Object.defineProperty(exports, 'a', { enumerable: true, get: function () { return source.x; } });
Object.defineProperty(exports, 'b', { enumerable: true, value: 'b' });
Object.defineProperty(exports, 'c', { get: function get() { return source; } });
Object.defineProperty(exports, 'd', { enumerable: true, get: () => source.x });
Object.defineProperty(exports, 'e', { enumerable: true, get() { return source.x; } });
Object.defineProperty(exports, 'f', { enumerable: false, value: 'f' });
Object.defineProperty(module.exports, 'g', { value: 'g' });
