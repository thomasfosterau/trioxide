// The functions of util.types, which go by what an object is rather than by its prototype.

import { provided } from 'internal/optional';
import { kind } from 'native:util';

const isOne =
  (...kinds) =>
  (value) =>
    kinds.includes(kind(value));

const typedArrays = [
  'Uint8Array',
  'Uint8ClampedArray',
  'Uint16Array',
  'Uint32Array',
  'Int8Array',
  'Int16Array',
  'Int32Array',
  'Float16Array',
  'Float32Array',
  'Float64Array',
  'BigInt64Array',
  'BigUint64Array',
];
const boxes = ['BigInt', 'Boolean', 'Number', 'String', 'Symbol'];

export const types = {
  isExternal: () => false,
  isDate: isOne('Date'),
  isArgumentsObject: isOne('Arguments'),
  isBigIntObject: isOne('BigInt'),
  isBooleanObject: isOne('Boolean'),
  isNumberObject: isOne('Number'),
  isStringObject: isOne('String'),
  isSymbolObject: isOne('Symbol'),
  isBoxedPrimitive: isOne(...boxes),
  isNativeError: isOne('Error'),
  isRegExp: isOne('RegExp'),
  isAsyncFunction: isOne('AsyncFunction', 'AsyncGeneratorFunction'),
  isGeneratorFunction: isOne('GeneratorFunction', 'AsyncGeneratorFunction'),
  isGeneratorObject: isOne('Generator'),
  isPromise: isOne('Promise'),
  isMap: isOne('Map'),
  isSet: isOne('Set'),
  isMapIterator: isOne('Map Iterator'),
  isSetIterator: isOne('Set Iterator'),
  isWeakMap: isOne('WeakMap'),
  isWeakSet: isOne('WeakSet'),
  isArrayBuffer: isOne('ArrayBuffer'),
  isDataView: isOne('DataView'),
  isSharedArrayBuffer: isOne('SharedArrayBuffer'),
  isProxy: isOne('Proxy'),
  isModuleNamespaceObject: isOne('Module'),
  isAnyArrayBuffer: isOne('ArrayBuffer', 'SharedArrayBuffer'),
  isArrayBufferView: (value) => ArrayBuffer.isView(value),
  isTypedArray: isOne(...typedArrays),
  ...Object.fromEntries(typedArrays.map((name) => [`is${name}`, isOne(name)])),
  // Only programs with node:crypto have keys.
  isKeyObject: (value) => provided('isKeyObject')?.(value) ?? false,
  isCryptoKey: (value) => provided('isCryptoKey')?.(value) ?? false,
};
