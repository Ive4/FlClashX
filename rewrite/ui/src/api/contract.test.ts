import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { createAppClient, parseEvent, parseSnapshot, type AppClient } from './bridge.ts';
import {
  COMMANDS,
  RUNTIME_EVENT,
  type AppError,
  type AppEvent,
  type AppSnapshot,
  type ReadRequest,
} from './generated.ts';
import {
  isAppError,
  isProfileId,
  isProfileInputs,
  isReadReply,
  isReadRequest,
  isRequestId,
  isWriteReply,
  isWriteRequest,
} from './generated.validators.js';
import { MockAppClient } from './mock.ts';
import { cursorDecision, followRuntime } from './runtime.ts';

function fixture(file: string): unknown {
  return JSON.parse(readFileSync(new URL('../../../fixtures/v1/' + file, import.meta.url), 'utf8'));
}

function field(payload: unknown, name: string): unknown {
  assert(typeof payload === 'object' && payload !== null && Object.hasOwn(payload, name));
  return Object.getOwnPropertyDescriptor(payload, name)?.value;
}

function array(value: unknown): unknown[] {
  assert(Array.isArray(value));
  return value;
}

const scenarios = fixture('scenarios.json');
const noConfiguration = parseSnapshot(field(scenarios, 'noConfiguration'));
const restarted = parseSnapshot(field(scenarios, 'restarted'));
const [old, duplicate, next, gap] = array(fixture('session-events.json')).map(parseEvent);
assert(old && duplicate && next && gap);

test('keeps large IDs and source ordering lossless', () => {
  const inputs = fixture('profiles.json');
  assert(isProfileInputs(inputs));
  assert.deepEqual(inputs.sources.map(({ id }) => id), ['9007199254740993', '9007199254740995']);
  assert.deepEqual(inputs.enabledIds, ['9007199254740995', '9007199254740993']);
  assert(inputs.sources.every(({ content }) => content.includes('自动选择')));
  assert(isProfileId('0001'));
  assert(!isProfileId(9007199254740992));
  assert(!isProfileId('429x'));
  assert(!isRequestId('AAAAAAAA-0000-4000-8000-000000000000'));
});

test('rejects an unsupported bridge version before reading its payload', () => {
  assert.throws(() => parseSnapshot({ version: 2 }), { code: 'version_conflict' });
  assert.throws(() => parseEvent({ version: 2 }), { code: 'version_conflict' });
  assert.throws(() => parseEvent({ version: '1' }), { code: 'validation_failed' });
  assert.throws(() => parseSnapshot({ ...noConfiguration, rawPath: 'private' }), {
    code: 'validation_failed',
  });
});

test('represents all wire domains with closed, validated request and reply shapes', () => {
  const wire = fixture('wire-messages.json');
  const reads = array(field(wire, 'reads'));
  const readReplies = array(field(wire, 'readReplies'));
  const writes = array(field(wire, 'writes'));
  const writeReplies = array(field(wire, 'writeReplies'));
  const errors = array(field(wire, 'errors'));
  assert(reads.every(isReadRequest));
  assert(readReplies.every(isReadReply));
  assert(writes.every(isWriteRequest));
  assert(writeReplies.every(isWriteReply));
  assert(errors.every(isAppError));
  assert.equal(new Set(writes.map(({ action }) => action.kind)).size, 7);
  assert(!isReadRequest({ kind: 'runtime', query: { kind: 'list' } }));
  assert(!isWriteRequest({
    ...writes[0],
    action: { kind: 'runtime', action: { kind: 'setConnection', running: true, mode: 'rule' } },
  }));
  assert(!isAppError({ ...errors[0], message: '/private/user/path' }));
});

test('keeps unconfigured, denied, active and rejected revisions distinct', () => {
  const permissionDenied = parseSnapshot(field(scenarios, 'permissionDenied'));
  const success = parseSnapshot(field(scenarios, 'twoSourceSuccess'));
  const replacementFailed = parseSnapshot(field(scenarios, 'replacementFailed'));
  assert.equal(noConfiguration.state.config.primaryProfile, null);
  assert.equal(permissionDenied.state.phase.kind, 'failed');
  assert.equal(permissionDenied.state.phase.error.code, 'permission_denied');
  assert.equal(success.state.config.primaryProfile, '9007199254740995');
  assert.deepEqual(success.state.core.selectedNodes.map(({ group }) => group.name), ['自动选择', '自动选择']);
  assert.notEqual(
    success.state.core.selectedNodes[0]?.group.sourceId,
    success.state.core.selectedNodes[1]?.group.sourceId,
  );
  assert.equal(replacementFailed.state.config.runningRevision, success.state.config.runningRevision);
  assert.notEqual(replacementFailed.state.config.savedRevision, success.state.config.runningRevision);
  assert.equal(replacementFailed.state.config.latestApply?.effect, 'draftOnly');
});

test('declares platform capabilities without treating ordinary iOS as managed', () => {
  const platforms = fixture('platforms.json');
  const windows = parseSnapshot(field(platforms, 'windows'));
  const android = parseSnapshot(field(platforms, 'android'));
  const ios = parseSnapshot(field(platforms, 'ios'));
  assert.equal(windows.capabilities.tun, true);
  assert.equal(windows.state.takeover.tun, 'on');
  assert.equal(android.capabilities.androidPackageLists, true);
  assert.equal(android.state.takeover.vpnHttpProxy, 'on');
  assert.equal(ios.capabilities.desktopAppRoutes, false);
  assert.equal(ios.capabilities.managedPerAppVpn, false);
});

test('ignores duplicates and old sessions and detects genuine sequence gaps', () => {
  assert.equal(cursorDecision(duplicate.cursor, old), 'ignore');
  assert.equal(cursorDecision(duplicate.cursor, duplicate), 'ignore');
  assert.equal(cursorDecision(duplicate.cursor, gap), 'resnapshot');
  assert.equal(cursorDecision(duplicate.cursor, { ...gap, previousSequence: duplicate.cursor.sequence }), 'resnapshot');
  assert.equal(cursorDecision(duplicate.cursor, next), 'apply');
  assert.equal(cursorDecision(restarted.cursor, next), 'ignore');
});

test('subscribes before snapshot and repairs a dropped frame across a host restart', async () => {
  const mock = new MockAppClient(noConfiguration);
  let subscriptionReady = false;
  let snapshots = 0;
  const switched = Promise.withResolvers<void>();
  const client: AppClient = {
    read: mock.read.bind(mock),
    write: mock.write.bind(mock),
    subscribe: async (listener) => {
      const stop = await mock.subscribe(listener);
      subscriptionReady = true;
      return stop;
    },
    snapshot: async () => {
      assert(subscriptionReady);
      const snapshot = await mock.snapshot();
      if (++snapshots === 1) mock.emit(next);
      return snapshot;
    },
  };

  const received: AppSnapshot[] = [];
  const stop = await followRuntime(
    client,
    (snapshot) => {
      received.push(snapshot);
      if (snapshot.cursor.sessionId === restarted.cursor.sessionId) switched.resolve();
    },
    switched.reject,
  );
  assert.deepEqual(received.map(({ cursor }) => cursor), [noConfiguration.cursor, next.cursor]);

  mock.replaceSnapshot(restarted);
  mock.emit(gap);
  await switched.promise;
  mock.emit(next);
  stop();
  assert.deepEqual(received.map(({ cursor }) => cursor), [noConfiguration.cursor, next.cursor, restarted.cursor]);
  assert.equal(snapshots, 2);
});

test('confirms a newly observed session against the host snapshot', async () => {
  const mock = new MockAppClient(noConfiguration);
  const observed = Promise.withResolvers<AppSnapshot>();
  const stop = await followRuntime(
    mock,
    (snapshot) => {
      if (snapshot.cursor.sessionId === restarted.cursor.sessionId) observed.resolve(snapshot);
    },
    observed.reject,
  );
  mock.replaceSnapshot(restarted);
  mock.emit({
    ...next,
    cursor: { ...next.cursor, sessionId: restarted.cursor.sessionId },
  });
  assert.deepEqual(await observed.promise, restarted);
  stop();
});

test('mock deduplicates retries with the same request ID', async () => {
  const entries = fixture('wire-messages.json');
  const [request] = array(field(entries, 'writes'));
  const [reply] = array(field(entries, 'writeReplies'));
  assert(isWriteRequest(request) && isWriteReply(reply));
  let attempts = 0;
  const mock: AppClient = new MockAppClient(noConfiguration, {
    write: () => {
      attempts += 1;
      return reply;
    },
  });
  const results = await Promise.all([mock.write(request), mock.write(request)]);
  assert.deepEqual(results, [reply, reply]);
  assert.equal(attempts, 1);
});

test('bridge uses its three commands and event channel, and suppresses raw transport errors', async () => {
  const sent: string[] = [];
  let receive: ((payload: unknown) => void) | undefined;
  let unsubscribed = false;
  const invalidEvents: AppError[] = [];
  const events: AppEvent[] = [];
  const bridge = createAppClient({
    invoke: async (command, args) => {
      sent.push(command);
      if (command === COMMANDS.snapshot) return noConfiguration;
      if (command === COMMANDS.read) {
        assert.deepEqual(args, { request: { kind: 'runtime', query: { kind: 'detail' } } });
        return { kind: 'runtime', detail: { state: noConfiguration.state, groups: [] } };
      }
      throw new Error('raw user path and credentials');
    },
    listen: async (event, onPayload) => {
      sent.push(event);
      receive = onPayload;
      return () => { unsubscribed = true; };
    },
  }, (error) => invalidEvents.push(error));

  const stop = await bridge.subscribe((event) => events.push(event));
  assert(receive);
  receive(next);
  receive({ ...next, version: 2 });
  assert.deepEqual(events, [next]);
  assert.deepEqual(invalidEvents, [
    { code: 'version_conflict', field: null, profile_id: null, retryable: false },
  ]);
  assert.deepEqual(await bridge.snapshot(), noConfiguration);
  assert.equal((await bridge.read({ kind: 'runtime', query: { kind: 'detail' } })).kind, 'runtime');
  const [write] = array(field(fixture('wire-messages.json'), 'writes'));
  assert(isWriteRequest(write));
  await assert.rejects(bridge.write(write), {
    code: 'network_unavailable', field: null, profile_id: null, retryable: true,
  });
  assert.deepEqual(sent, [RUNTIME_EVENT, COMMANDS.snapshot, COMMANDS.read, COMMANDS.write]);
  stop();
  assert(unsubscribed);
});

function checkClosedUnion(request: ReadRequest) {
  if (request.kind === 'runtime') {
    // @ts-expect-error A runtime request has no profile preview query.
    const invalid: typeof request.query.kind = 'preview';
    return invalid;
  }
}

void checkClosedUnion;
