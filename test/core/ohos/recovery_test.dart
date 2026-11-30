import 'dart:async';

import 'package:fl_clash/core/ohos/recovery.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late OhosCoreRecovery recovery;
  late List<String> events;
  late bool wanted;
  late bool eligible;
  late int calls;
  late Future<bool> Function() restore;

  setUp(() {
    events = [];
    wanted = true;
    eligible = true;
    calls = 0;
    restore = () async => true;
    recovery = OhosCoreRecovery(
      recover: () {
        calls++;
        return restore();
      },
      shouldRecover: () => wanted,
      canRecover: () async => eligible,
      record: events.add,
    );
  });

  tearDown(() => recovery.dispose());

  testWidgets('background recovery waits two seconds then stops on success', (
    tester,
  ) async {
    recovery.request();
    await tester.pump(const Duration(milliseconds: 1999));
    expect(calls, 0);

    await tester.pump(const Duration(milliseconds: 1));
    expect(calls, 1);
    expect(events, contains('recovery_in_background'));
    expect(events.last, 'recovery_succeeded');

    recovery.setForeground(true);
    await tester.pump(const Duration(minutes: 2));
    expect(calls, 1);
  });

  testWidgets('failures back off in the background and stop after five tries', (
    tester,
  ) async {
    restore = () async {
      eligible = false;
      if (calls.isOdd) throw StateError('native start failed');
      return false;
    };
    recovery.request();

    var attempts = 0;
    for (final seconds in [2, 4, 8, 16, 32]) {
      await tester.pump(Duration(milliseconds: seconds * 1000 - 1));
      expect(calls, attempts);
      await tester.pump(const Duration(milliseconds: 1));
      expect(calls, ++attempts);
    }
    expect(events.where((event) => event == 'recovery_failed'), hasLength(5));
    expect(events.last, 'recovery_exhausted');

    recovery.setForeground(true);
    await tester.pump(const Duration(minutes: 2));
    expect(calls, 5);
  });

  testWidgets('a new disconnect after success starts at two seconds again', (
    tester,
  ) async {
    restore = () async => false;
    recovery.request();
    await tester.pump(const Duration(seconds: 2));
    expect(calls, 1);

    restore = () async => true;
    await tester.pump(const Duration(seconds: 4));
    expect(calls, 2);
    expect(events.last, 'recovery_succeeded');

    recovery.request();
    await tester.pump(const Duration(seconds: 2));
    expect(calls, 3);
    expect(events.last, 'recovery_succeeded');
  });

  testWidgets('stop cancels the next retry', (tester) async {
    restore = () async => false;
    recovery.request();
    await tester.pump(const Duration(seconds: 2));
    expect(calls, 1);

    wanted = false;
    await tester.pump(const Duration(seconds: 4));
    expect(calls, 1);
    expect(events.last, 'recovery_cancelled');
  });

  testWidgets('duplicate crashes and foreground changes keep one retry timer', (
    tester,
  ) async {
    final result = Completer<bool>();
    restore = () => result.future;
    recovery.request();
    await tester.pump(const Duration(seconds: 1));
    recovery.request();
    recovery.setForeground(true);
    await tester.pump(const Duration(seconds: 1));
    expect(calls, 1);

    recovery.request();
    await tester.pump(const Duration(minutes: 2));
    expect(calls, 1);
    result.complete(true);
    await tester.pump();
    await tester.pump(const Duration(minutes: 2));
    expect(calls, 1);
    expect(events.last, 'recovery_succeeded');
  });

  testWidgets('disposal cancels a pending restart', (tester) async {
    recovery.request();
    recovery.dispose();
    await tester.pump(const Duration(seconds: 2));
    expect(calls, 0);
  });

  testWidgets('a clean native teardown during the wait prevents a restart', (
    tester,
  ) async {
    recovery.request();
    await tester.pump(const Duration(seconds: 1));
    eligible = false;
    await tester.pump(const Duration(seconds: 1));
    expect(calls, 0);
    expect(events.last, 'recovery_cancelled');
  });
}
