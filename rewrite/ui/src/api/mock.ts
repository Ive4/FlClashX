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

interface RecordedWrite {
  actionKey: string;
  receipt?: Promise<WriteReply>;
}

function actionKey(action: WriteRequest['action']): string {
  let boundAction = action;
  if (action.kind === 'profiles' && action.action.kind === 'import') {
    const { kind, items, label } = action.action;
    boundAction = { kind: 'profiles', action: { kind, items, ...(label != null && { label }) } };
  }
  if (action.kind === 'profiles' && action.action.kind === 'importLocalProxy') {
    const { kind, label, address, username } = action.action;
    boundAction = { kind: 'profiles', action: { kind, label, address, ...(username != null && { username }) } };
  }
  return JSON.stringify(boundAction, (_key, value: unknown) => {
    if (value === null || typeof value !== 'object' || Array.isArray(value)) return value;
    const entries: [string, unknown][] = Object.entries(value);
    entries.sort(([left], [right]) => {
      if (left === right) return 0;
      return left < right ? -1 : 1;
    });
    return Object.fromEntries(entries);
  });
}

export class MockAppClient implements AppClient {
  readonly #listeners = new Set<(event: AppEvent) => void>();
  readonly #writes = new Map<RequestId, RecordedWrite>();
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
    const original = structuredClone(request);
    const key = actionKey(original.action);
    const recorded = this.#writes.get(original.requestId);
    if (recorded) {
      if (recorded.actionKey !== key) throw contractError('validation_failed');
      if (recorded.receipt) return parseWriteReply(original, await recorded.receipt);
    }

    const receipt = Promise.resolve().then(() => {
      if (!this.#handlers.write) throw contractError('unsupported_config');
      return this.#handlers.write(structuredClone(original));
    });
    const entry: RecordedWrite = { actionKey: key, receipt };
    this.#writes.set(original.requestId, entry);
    const reply = parseWriteReply(original, await receipt);
    if (reply.kind === 'profiles' && (
      (reply.reply.kind === 'import' && reply.reply.results.some((slot) => slot.kind === 'failed'))
      || (reply.reply.kind === 'refresh' && reply.reply.issues.length > 0)
    )) {
      delete entry.receipt;
    }
    return reply;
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
