import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { createAppClient, parseEvent, parseReadReply, parseSnapshot, parseWriteReply, type AppClient } from './bridge.ts';
import {
  COMMANDS,
  RUNTIME_EVENT,
  type AppError,
  type AppEvent,
  type AppSnapshot,
  type ReadRequest,
  type WriteReply,
  type WriteRequest,
} from './generated.ts';
import {
  isApplicationRules,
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
import { applyEvent, cursorDecision, followRuntime } from './runtime.ts';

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
const firstRestartEvent = parseEvent({
  ...next,
  cursor: { ...restarted.cursor, sequence: '1' },
  previousSequence: restarted.cursor.sequence,
});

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
  assert.throws(() => parseEvent({ version: 65_536 }), { code: 'validation_failed' });
  assert.throws(() => parseEvent({ version: 0.5 }), { code: 'validation_failed' });
  assert.equal(parseEvent(JSON.parse(JSON.stringify(next).replace('"version":1', '"version":1.0'))).version, 1);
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

test('accepts editor indexes only for the requested kind, document, version and generation', () => {
  const document = 'aaaaaaaa-0000-4000-8000-000000000000';
  const stamp = { document, version: 2, generation: 3 };
  const request = {
    kind: 'editor',
    query: { kind: 'folds', ...stamp, firstLine: 0, lineCount: 20, tabSize: 2 },
  };
  assert(isReadRequest(request));

  const reply = { kind: 'folds', ...stamp, folds: [{ startLine: 0, endLine: 4 }] };
  assert.deepEqual(parseReadReply(request, { kind: 'editor', reply }), { kind: 'editor', reply });
  for (const unexpected of [
    { kind: 'guides', ...stamp, guides: [] },
    { ...reply, document: 'bbbbbbbb-0000-4000-8000-000000000000' },
    { ...reply, version: 1 },
    { ...reply, generation: 2 },
  ]) {
    const payload = { kind: 'editor', reply: unexpected };
    assert(isReadReply(payload));
    assert.throws(() => parseReadReply(request, payload), { code: 'validation_failed' });
  }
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

test('releases the runtime listener when the first snapshot is still outstanding', async () => {
  const mock = new MockAppClient(noConfiguration);
  const controller = new AbortController();
  const snapshotStarted = Promise.withResolvers<void>();
  const snapshotReply = Promise.withResolvers<AppSnapshot>();
  let unlistens = 0;
  const received: AppSnapshot[] = [];
  const client: AppClient = {
    read: mock.read.bind(mock),
    write: mock.write.bind(mock),
    subscribe: async (listener) => {
      const stop = await mock.subscribe(listener);
      return () => { unlistens++; stop(); };
    },
    snapshot: () => {
      snapshotStarted.resolve();
      return snapshotReply.promise;
    },
  };
  const follow = followRuntime(client, (snapshot) => received.push(snapshot), (error) => { throw error; }, controller.signal);
  await snapshotStarted.promise;
  controller.abort();
  const immediateUnlistens = unlistens;
  snapshotReply.resolve(noConfiguration);
  (await follow)();

  assert.equal(immediateUnlistens, 1);
  assert.equal(unlistens, 1);
  assert.deepEqual(received, []);
});

test('releases a listener that is registered after the runtime view has closed', async () => {
  const controller = new AbortController();
  const mock = new MockAppClient(noConfiguration);
  const subscribed = Promise.withResolvers<() => void>();
  let snapshotReads = 0;
  let unlistens = 0;
  const client: AppClient = {
    read: mock.read.bind(mock),
    write: mock.write.bind(mock),
    subscribe: () => subscribed.promise,
    snapshot: async () => { snapshotReads++; return noConfiguration; },
  };
  const follow = followRuntime(client, () => {}, (error) => { throw error; }, controller.signal);
  controller.abort();
  subscribed.resolve(() => { unlistens++; });
  (await follow)();

  assert.equal(unlistens, 1);
  assert.equal(snapshotReads, 0);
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
  mock.emit(firstRestartEvent);
  assert.deepEqual(await observed.promise, applyEvent(restarted, firstRestartEvent));
  stop();
});

test('replays the event that triggered recovery if the snapshot bridges the gap', async () => {
  const mock = new MockAppClient(noConfiguration);
  const received: AppSnapshot[] = [];
  const errors: unknown[] = [];
  const bridged = parseSnapshot({
    ...noConfiguration,
    cursor: { ...gap.cursor, sequence: gap.previousSequence },
  });
  let hostSnapshot = noConfiguration;
  const client: AppClient = {
    subscribe: mock.subscribe.bind(mock),
    read: mock.read.bind(mock),
    write: mock.write.bind(mock),
    snapshot: async () => hostSnapshot,
  };
  const stop = await followRuntime(client, (value) => received.push(value), (error) => errors.push(error));

  hostSnapshot = bridged;
  mock.emit(gap);
  await new Promise<void>((resolve) => setImmediate(resolve));
  stop();

  assert.deepEqual(errors, []);
  assert.deepEqual(received.map(({ cursor }) => cursor), [noConfiguration.cursor, bridged.cursor, gap.cursor]);
  assert.deepEqual(received.at(-1)?.state.phase, { kind: 'stopped' });
});

test('reports a remaining gap so the UI can reconnect', async () => {
  const mock = new MockAppClient(noConfiguration);
  const received: AppSnapshot[] = [];
  const errors: unknown[] = [];
  const stop = await followRuntime(mock, (value) => received.push(value), (error) => errors.push(error));

  mock.emit(gap);
  await new Promise<void>((resolve) => setImmediate(resolve));
  mock.emit(next);
  stop();

  assert.deepEqual(received, [noConfiguration]);
  assert.equal(errors.length, 1);
  assert(isAppError(errors[0]));
  assert.equal(errors[0].code, 'stale_session');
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

test('mock rejects different payloads under the same request ID before and after completion', async () => {
  const requestId = '00000000-0000-4000-8000-000000000070';
  assert(isRequestId(requestId));
  const stable: WriteRequest = {
    requestId,
    action: { kind: 'update', action: { kind: 'check', channel: 'stable' } },
  };
  const preview: WriteRequest = {
    requestId,
    action: { kind: 'update', action: { kind: 'check', channel: 'preview' } },
  };
  const receipt: WriteReply = { kind: 'update', reply: { kind: 'current' } };
  const pendingReceipt = Promise.withResolvers<WriteReply>();
  let writes = 0;
  const client = new MockAppClient(noConfiguration, {
    write: () => {
      writes += 1;
      return pendingReceipt.promise;
    },
  });

  const first = client.write(stable);
  const equivalent = client.write({
    action: { action: { channel: 'stable', kind: 'check' }, kind: 'update' },
    requestId,
  });
  const inFlightMismatch = assert.rejects(client.write(preview), { code: 'validation_failed' });
  pendingReceipt.resolve(receipt);
  const [one, two] = await Promise.all([first, equivalent, inFlightMismatch]);
  assert.deepEqual([one, two], [receipt, receipt]);
  await assert.rejects(client.write(preview), { code: 'validation_failed' });
  assert.deepEqual(await client.write(stable), receipt);
  assert.equal(writes, 1);
});

test('mock binds the request to the payload at the time of the first write', async () => {
  const requestId = '00000000-0000-4000-8000-000000000071';
  assert(isRequestId(requestId));
  const request: WriteRequest = {
    requestId,
    action: { kind: 'update', action: { kind: 'check', channel: 'stable' } },
  };
  const original = structuredClone(request);
  const seen: WriteRequest[] = [];
  const client = new MockAppClient(noConfiguration, {
    write: (input) => {
      seen.push(input);
      return { kind: 'update', reply: { kind: 'current' } };
    },
  });

  const first = client.write(request);
  request.action = { kind: 'update', action: { kind: 'check', channel: 'preview' } };
  await first;
  assert.deepEqual(seen, [original]);
  await assert.rejects(client.write(request), { code: 'validation_failed' });
  assert.deepEqual(await client.write(original), { kind: 'update', reply: { kind: 'current' } });
  assert.equal(seen.length, 1);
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

test('validates reply operation in both transport and mock', async () => {
  const request: ReadRequest = { kind: 'profiles', query: { kind: 'list' } };
  const validReplies = array(field(fixture('wire-messages.json'), 'readReplies'));
  const preview = validReplies[1];
  assert(isReadReply(preview));
  assert.equal(preview.kind, 'profiles');
  const transport = createAppClient({
    invoke: async () => preview,
    listen: async () => () => {},
  }, () => {});
  const mock = new MockAppClient(noConfiguration, { read: () => preview });
  for (const client of [transport, mock]) {
    await assert.rejects(client.read(request), { code: 'validation_failed' });
  }
});

test('rechecks a new event session after a stale host snapshot', async () => {
  const mock = new MockAppClient(noConfiguration);
  const firstProbe = Promise.withResolvers<void>();
  let calls = 0;
  const published: AppSnapshot[] = [];
  const client: AppClient = {
    subscribe: mock.subscribe.bind(mock),
    read: mock.read.bind(mock),
    write: mock.write.bind(mock),
    snapshot: async () => {
      const snapshot = await mock.snapshot();
      if (++calls === 2) firstProbe.resolve();
      return snapshot;
    },
  };
  const stop = await followRuntime(client, (snapshot) => published.push(snapshot), (error) => { throw error; });
  mock.emit(firstRestartEvent);
  await firstProbe.promise;
  mock.replaceSnapshot(restarted);
  mock.emit(firstRestartEvent);
  await new Promise<void>((resolve) => setImmediate(resolve));
  stop();
  assert.deepEqual(published.map(({ cursor }) => cursor), [noConfiguration.cursor, firstRestartEvent.cursor]);
});

test('keeps the order and each filter when automatic routing uses same-name groups', () => {
  const rules = fixture('application-routing.json');
  assert(isApplicationRules(rules));
  const [manual, automatic, ordinary] = rules.rules.map(({ route }) => route);
  assert(manual?.kind === 'group' && manual.target.kind === 'manual');
  assert(automatic?.kind === 'group' && automatic.target.kind === 'automatic');
  assert.deepEqual(automatic.target.candidates.map(({ group, nodeNameFilter }) => [
    group.sourceId, group.name, nodeNameFilter,
  ]), [
    ['9007199254740995', '自动选择', '东京'],
    ['9007199254740993', '自动选择', '香港'],
  ]);
  assert.equal(automatic.fallback, 'reject');
  assert.equal(ordinary?.kind, 'profile');
  const emptyTarget = { ...automatic, target: { kind: 'automatic', candidates: [] } };
  assert(!isApplicationRules({ ...rules, rules: [{ ...rules.rules[1], route: emptyTarget }] }));
});

test('publishes applied core observations and source revision together while observing updates', async () => {
  const initial = parseSnapshot(field(scenarios, 'twoSourceSuccess'));
  const samples = fixture('applied-events.json');
  const recovered = parseSnapshot(field(samples, 'recovered'));
  const applied = parseEvent(field(samples, 'applied'));
  const download = parseEvent(field(samples, 'download'));
  const verifying = parseEvent(field(samples, 'verify'));
  const cleared = parseEvent(field(samples, 'cleared'));
  const lateTraffic = parseEvent(field(samples, 'lateTraffic'));
  assert(applied.delta.kind === 'applied');
  assert.throws(() => parseEvent({ ...applied, delta: { kind: 'core', core: applied.delta } }), {
    code: 'validation_failed',
  });

  const mock = new MockAppClient(initial);
  const observed: AppSnapshot[] = [];
  const stop = await followRuntime(mock, (snapshot) => observed.push(snapshot), (error) => { throw error; });
  for (const event of [applied, download, verifying, cleared, lateTraffic]) mock.emit(event);
  stop();

  assert.deepEqual(observed.map(({ state }) => [
    state.config.runningRevision,
    state.core.selectedNodes.map(({ group }) => group.sourceId),
    state.update?.phase.kind ?? null,
  ]), [
    [initial.state.config.runningRevision, ['9007199254740993', '9007199254740995'], null],
    [recovered.state.config.runningRevision, ['9007199254740993'], null],
    [recovered.state.config.runningRevision, ['9007199254740993'], 'downloading'],
    [recovered.state.config.runningRevision, ['9007199254740993'], 'verifying'],
    [recovered.state.config.runningRevision, ['9007199254740993'], null],
    [recovered.state.config.runningRevision, ['9007199254740993'], null],
  ]);
  assert.deepEqual(observed[2], recovered);
  assert.equal(observed.at(-1)?.cursor.sequence, lateTraffic.cursor.sequence);
  assert.equal(observed.at(-1)?.state.core.traffic.downloadBytes, '0');
});

test('correlates host acknowledgments, restore previews, and verified update receipts', () => {
  const messages = fixture('wire-messages.json');
  const requests = array(field(messages, 'writes'));
  const replies = array(field(messages, 'writeReplies'));
  const identities = [[6, 8], [8, 6], [9, 9], [10, 10]];
  for (const ids of identities) {
    const [requestIndex, replyIndex] = ids;
    assert(requestIndex !== undefined && replyIndex !== undefined);
    const request = requests[requestIndex];
    assert(isWriteRequest(request));
    assert.deepEqual(parseWriteReply(request, replies[replyIndex]), replies[replyIndex]);
  }
  const [first] = requests;
  const confirm = requests[10];
  const acknowledgment = replies[10];
  const restore = requests[6];
  const install = requests[8];
  assert(isWriteRequest(first) && isWriteRequest(confirm) && isWriteRequest(restore) && isWriteRequest(install));
  assert(isWriteReply(acknowledgment) && acknowledgment.kind === 'native' && acknowledgment.reply.kind === 'ack');
  assert.throws(() => parseWriteReply({ ...confirm, requestId: first.requestId }, acknowledgment), {
    code: 'validation_failed',
  });
  assert.throws(() => parseWriteReply(restore, replies[4]), { code: 'validation_failed' });
  assert.throws(() => parseWriteReply(install, { kind: 'update', reply: { kind: 'current' } }), {
    code: 'validation_failed',
  });
});


test('accepts refresh-all results and rejects foreign profiles or issues for explicit refreshes', () => {
  const request = (ids: string[]): WriteRequest => {
    const request = { requestId: '00000000-0000-4000-8000-000000000001',
      action: { kind: 'profiles', action: { kind: 'refresh', ids } } };
    assert(isWriteRequest(request));
    return request;
  };
  const reply = { kind: 'profiles', reply: { kind: 'refresh', profiles: [
    { id: '21', label: 'Remote', format: 'yaml', draftRevision: '1' },
  ], issues: [] } };
  assert.deepEqual(parseWriteReply(request([]), reply), reply);
  assert.throws(() => parseWriteReply(request(['22']), reply));
  const issues = [{code:'permission_denied',field:'ageCredential',profile_id:'22',retryable:false}];
  assert.throws(() => parseWriteReply(request(['21']), {...reply, reply:{...reply.reply, issues}}));
});
