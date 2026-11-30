import {
  BRIDGE_VERSION,
  COMMANDS,
  RUNTIME_EVENT,
  type AppError,
  type AppEvent,
  type AppSnapshot,
  type ErrorCode,
  type ReadReply,
  type ReadRequest,
  type RequestId,
  type WriteReply,
  type WriteRequest,
} from './generated.ts';
import {
  isAppError,
  isAppEvent,
  isAppSnapshot,
  isReadReply,
  isReadRequest,
  isRequestId,
  isWriteReply,
  isWriteRequest,
} from './generated.validators.js';
import { matchesReadReply, matchesWriteReply } from './correlation.ts';

export interface AppClient {
  snapshot(): Promise<AppSnapshot>;
  read(request: ReadRequest): Promise<ReadReply>;
  write(request: WriteRequest): Promise<WriteReply>;
  subscribe(listener: (event: AppEvent) => void): Promise<() => void>;
}

interface BridgeTransport {
  invoke(command: string, args?: { request: ReadRequest | WriteRequest }): Promise<unknown>;
  listen(event: string, receive: (payload: unknown) => void): Promise<() => void>;
}

export function contractError(code: ErrorCode, retryable = false): AppError {
  return { code, field: null, profile_id: null, retryable };
}

function requireVersion(payload: unknown): void {
  if (
    typeof payload !== 'object' || payload === null || !('version' in payload)
    || typeof payload.version !== 'number'
    || !Number.isInteger(payload.version) || payload.version < 0 || payload.version > 0xffff
  ) {
    throw contractError('validation_failed');
  }

  if (payload.version !== BRIDGE_VERSION) {
    throw contractError('version_conflict');
  }
}

export function parseSnapshot(payload: unknown): AppSnapshot {
  requireVersion(payload);
  if (!isAppSnapshot(payload)) throw contractError('validation_failed');
  return payload;
}

export function parseEvent(payload: unknown): AppEvent {
  requireVersion(payload);
  if (!isAppEvent(payload)) throw contractError('validation_failed');
  return payload;
}

export function newRequestId(): RequestId {
  const value = crypto.randomUUID();
  if (!isRequestId(value)) throw contractError('validation_failed');
  return value;
}

export function parseReadReply(request: ReadRequest, payload: unknown): ReadReply {
  if (!isReadReply(payload) || !matchesReadReply(request, payload)) {
    throw contractError('validation_failed');
  }
  return payload;
}

export function parseWriteReply(request: WriteRequest, payload: unknown): WriteReply {
  if (!isWriteReply(payload) || !matchesWriteReply(request, payload)) {
    throw contractError('validation_failed');
  }
  return payload;
}

function safeBridgeError(reason: unknown): AppError {
  return isAppError(reason) ? reason : contractError('network_unavailable', true);
}

export function createAppClient(
  transport: BridgeTransport,
  onInvalidEvent: (error: AppError) => void,
): AppClient {
  async function invoke(
    command: string,
    args?: { request: ReadRequest | WriteRequest },
  ): Promise<unknown> {
    try {
      return await transport.invoke(command, args);
    } catch (reason) {
      throw safeBridgeError(reason);
    }
  }

  return {
    async snapshot() {
      return parseSnapshot(await invoke(COMMANDS.snapshot));
    },

    async read(request) {
      if (!isReadRequest(request)) throw contractError('validation_failed');
      return parseReadReply(request, await invoke(COMMANDS.read, { request }));
    },

    async write(request) {
      if (!isWriteRequest(request)) throw contractError('validation_failed');
      return parseWriteReply(request, await invoke(COMMANDS.write, { request }));
    },

    async subscribe(listener) {
      try {
        return await transport.listen(RUNTIME_EVENT, (payload) => {
          let event: AppEvent;
          try {
            event = parseEvent(payload);
          } catch (reason) {
            onInvalidEvent(safeBridgeError(reason));
            return;
          }
          listener(event);
        });
      } catch (reason) {
        throw safeBridgeError(reason);
      }
    },
  };
}
