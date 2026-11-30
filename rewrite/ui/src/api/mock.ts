import { contractError, parseReadReply, parseWriteReply, type AppClient } from './bridge.ts';
import type {
  AppEvent,
  AppSnapshot,
  ReadReply,
  ReadRequest,
  RequestId,
  WriteReply,
  WriteRequest,
} from './generated.ts';
import { isReadRequest, isWriteRequest } from './generated.validators.js';
import { applyEvent, cursorDecision } from './runtime.ts';

interface MockHandlers {
  read?(request: ReadRequest): ReadReply | Promise<ReadReply>;
  write?(request: WriteRequest): WriteReply | Promise<WriteReply>;
}

export class MockAppClient implements AppClient {
  readonly #listeners = new Set<(event: AppEvent) => void>();
  readonly #receipts = new Map<RequestId, Promise<WriteReply>>();
  readonly #handlers: MockHandlers;
  #current: AppSnapshot;

  constructor(initialSnapshot: AppSnapshot, handlers: MockHandlers = {}) {
    this.#current = structuredClone(initialSnapshot);
    this.#handlers = handlers;
  }

  async snapshot(): Promise<AppSnapshot> {
    return structuredClone(this.#current);
  }

  async read(request: ReadRequest): Promise<ReadReply> {
    if (!isReadRequest(request)) throw contractError('validation_failed');
    if (!this.#handlers.read) throw contractError('unsupported_config');
    return parseReadReply(request, await this.#handlers.read(request));
  }

  async write(request: WriteRequest): Promise<WriteReply> {
    if (!isWriteRequest(request)) throw contractError('validation_failed');
    const recorded = this.#receipts.get(request.requestId);
    if (recorded) return parseWriteReply(request, await recorded);

    const receipt = Promise.resolve().then(() => {
      if (!this.#handlers.write) throw contractError('unsupported_config');
      return this.#handlers.write(request);
    });
    this.#receipts.set(request.requestId, receipt);
    return parseWriteReply(request, await receipt);
  }

  async subscribe(listener: (event: AppEvent) => void): Promise<() => void> {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  }

  replaceSnapshot(snapshot: AppSnapshot): void {
    this.#current = structuredClone(snapshot);
  }

  emit(event: AppEvent): void {
    if (cursorDecision(this.#current.cursor, event) === 'apply') {
      this.#current = applyEvent(this.#current, structuredClone(event));
    }
    for (const listener of [...this.#listeners]) listener(structuredClone(event));
  }
}
