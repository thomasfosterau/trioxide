// `EventEmitterAsyncResource` of node:events, whose listeners run in the context it was made in.

import { AsyncResource } from 'async_hooks';
import { checkString } from 'internal/errors';
import { provide } from 'internal/optional';

class EventEmitterReferencingAsyncResource extends AsyncResource {
  #emitter;

  constructor(emitter, type, options) {
    super(type, options);
    this.#emitter = emitter;
  }

  get eventEmitter() {
    return this.#emitter;
  }
}

// `node:events` calls it, as the class it extends is there only then.
provide('events/asyncResource', (EventEmitter) =>
  class EventEmitterAsyncResource extends EventEmitter {
    #resource;

    constructor(options = undefined) {
      const own = typeof options === 'string' ? undefined : options;
      if (own === options && new.target === EventEmitterAsyncResource) checkString(own?.name, 'options.name');
      super(own);
      const name = own === options ? own?.name || new.target.name : options;
      this.#resource = new EventEmitterReferencingAsyncResource(this, name, own);
    }

    emit(event, ...args) {
      return this.#resource.runInAsyncScope(super.emit, this, event, ...args);
    }

    emitDestroy() {
      this.#resource.emitDestroy();
    }

    get asyncId() {
      return this.#resource.asyncId();
    }

    get triggerAsyncId() {
      return this.#resource.triggerAsyncId();
    }

    get asyncResource() {
      return this.#resource;
    }
  });
