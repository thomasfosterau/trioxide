// `node:v8`: V8's format for values, and what programs ask of the memory. There is no V8 here, so what
// only it knows is zero, and its flags change nothing.

import { Buffer } from 'buffer';
import { checkInteger, checkString, codedError, invalidArgumentValue } from 'internal/errors';
import { Deserializer, Serializer } from 'internal/v8/serdes';
import { inspect } from 'util';
import { heap, limits } from 'native:usage';

/** The classes of views by the numbers that Node writes for them */
const VIEWS = [
  Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array,
  Float64Array, DataView, Buffer, BigInt64Array, BigUint64Array, globalThis.Float16Array,
];
const BUFFER = VIEWS.indexOf(Buffer);

class DefaultSerializer extends Serializer {
  constructor() {
    super();
    this._setTreatArrayBufferViewsAsHostObjects(true);
  }

  _writeHostObject(view) {
    let index = BUFFER;
    if (view.constructor !== Buffer) {
      const name = Object.prototype.toString.call(view).slice('[object '.length, -1);
      index = VIEWS.findIndex((own) => own !== Buffer && own?.name === name);
      if (index === -1) throw new this._getDataCloneError(`Unserializable host object: ${inspect(view)}`);
    }
    this.writeUint32(index);
    this.writeUint32(view.byteLength);
    this.writeRawBytes(new Uint8Array(view.buffer, view.byteOffset, view.byteLength));
  }
}

class DefaultDeserializer extends Deserializer {
  _readHostObject() {
    const View = VIEWS[this.readUint32()];
    const length = this.readUint32();
    const start = this.buffer.byteOffset + this._readRawBytes(length);
    const size = View.BYTES_PER_ELEMENT || 1;
    const view = (buffer, offset) =>
      View === Buffer ? Buffer.from(buffer, offset, length) : new View(buffer, offset, length / size);
    if (start % size === 0) return view(this.buffer.buffer, start);
    const copy = Buffer.allocUnsafeSlow(length);
    copy.set(new Uint8Array(this.buffer.buffer, start, length));
    return view(copy.buffer, copy.byteOffset);
  }
}

function serialize(value) {
  const serializer = new DefaultSerializer();
  serializer.writeHeader();
  serializer.writeValue(value);
  return serializer.releaseBuffer();
}

function deserialize(buffer) {
  const deserializer = new DefaultDeserializer(buffer);
  deserializer.readHeader();
  return deserializer.readValue();
}

let most = 0;

function getHeapStatistics() {
  const [total, used] = heap();
  const [limit, available] = limits();
  most = Math.max(most, total);
  return {
    total_heap_size: total,
    total_heap_size_executable: 0,
    total_physical_size: total,
    total_available_size: available,
    used_heap_size: used,
    heap_size_limit: Number.isFinite(limit) && limit > 0 ? limit : total + available,
    malloced_memory: total,
    peak_malloced_memory: most,
    does_zap_garbage: 0,
    number_of_native_contexts: 1,
    number_of_detached_contexts: 0,
    total_global_handles_size: 0,
    used_global_handles_size: 0,
    external_memory: 0,
  };
}

const SPACES = [
  'read_only_space', 'new_space', 'old_space', 'code_space', 'shared_space', 'trusted_space',
  'new_large_object_space', 'large_object_space', 'code_large_object_space', 'shared_large_object_space',
  'trusted_large_object_space',
];

/** Every object is in what is the old space there. */
function getHeapSpaceStatistics() {
  const [total, used] = heap();
  return SPACES.map((name) => {
    const isOld = name === 'old_space';
    return {
      space_name: name,
      space_size: isOld ? total : 0,
      space_used_size: isOld ? used : 0,
      space_available_size: isOld ? total - used : 0,
      physical_space_size: isOld ? total : 0,
    };
  });
}

function getHeapCodeStatistics() {
  return {
    code_and_metadata_size: 0,
    bytecode_and_metadata_size: 0,
    external_script_source_size: 0,
    cpu_profiler_metadata_size: 0,
  };
}

function getCppHeapStatistics(type = 'detailed') {
  if (type !== 'brief' && type !== 'detailed') {
    throw invalidArgumentValue('type', type, "must be one of: 'brief', 'detailed'");
  }
  return {
    committed_size_bytes: 0,
    resident_size_bytes: 0,
    used_size_bytes: 0,
    space_statistics: [],
    type_names: [],
    detail_level: type,
  };
}

const cachedDataVersionTag = () => 0;
function setFlagsFromString(flags) {
  checkString(flags, 'flags');
}
function setHeapSnapshotNearHeapLimit(limit) {
  checkInteger(limit, 'limit', 1, 2 ** 32 - 1);
}
function stopCoverage() {}
function takeCoverage() {}

function isStringOneByteRepresentation(content) {
  checkString(content, 'content');
  return !/[^\0-\xff]/.test(content);
}

class GCProfiler {
  #startTime;

  start() {
    this.#startTime ??= Date.now();
  }

  stop() {
    if (this.#startTime === undefined) return undefined;
    const profile = { version: 1, startTime: this.#startTime, statistics: [], endTime: Date.now() };
    this.#startTime = undefined;
    return profile;
  }
}

function notBuilding() {
  throw codedError(Error, 'ERR_NOT_BUILDING_SNAPSHOT', 'Operation cannot be invoked when not building startup snapshot');
}
const startupSnapshot = {
  addDeserializeCallback: notBuilding,
  addSerializeCallback: notBuilding,
  setDeserializeMainFunction: notBuilding,
  isBuildingSnapshot: () => false,
};

export {
  DefaultDeserializer,
  DefaultSerializer,
  Deserializer,
  GCProfiler,
  Serializer,
  cachedDataVersionTag,
  deserialize,
  getCppHeapStatistics,
  getHeapCodeStatistics,
  getHeapSpaceStatistics,
  getHeapStatistics,
  isStringOneByteRepresentation,
  serialize,
  setFlagsFromString,
  setHeapSnapshotNearHeapLimit,
  startupSnapshot,
  stopCoverage,
  takeCoverage,
};

export default {
  cachedDataVersionTag,
  getHeapStatistics,
  getHeapSpaceStatistics,
  getHeapCodeStatistics,
  getCppHeapStatistics,
  setFlagsFromString,
  Serializer,
  Deserializer,
  DefaultSerializer,
  DefaultDeserializer,
  deserialize,
  takeCoverage,
  stopCoverage,
  serialize,
  startupSnapshot,
  setHeapSnapshotNearHeapLimit,
  GCProfiler,
  isStringOneByteRepresentation,
};
