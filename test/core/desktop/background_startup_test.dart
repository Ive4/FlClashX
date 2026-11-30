import 'dart:async';

import 'package:fl_clash/core/desktop/background_startup.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('a ready backend wins without probing the spawned process', () async {
    final ready = await waitForDesktopBackend(
      isReady: () async => true,
      isAlive: () async => throw StateError('unexpected liveness probe'),
    );

    expect(ready, isTrue);
  });

  test('an exited backend does not consume the startup timeout', () async {
    var readinessChecks = 0;
    final ready = await waitForDesktopBackend(
      isReady: () async {
        readinessChecks++;
        return false;
      },
      isAlive: () async => false,
      timeout: const Duration(minutes: 1),
      pollInterval: const Duration(minutes: 1),
    ).timeout(const Duration(seconds: 1));

    expect(ready, isFalse);
    expect(readinessChecks, 2);
  });

  test(
    'a competing backend can become ready as the spawned one exits',
    () async {
      var readinessChecks = 0;
      final ready = await waitForDesktopBackend(
        isReady: () async => ++readinessChecks == 2,
        isAlive: () async => false,
      );

      expect(ready, isTrue);
      expect(readinessChecks, 2);
    },
  );

  test('a live backend can publish readiness on a later poll', () async {
    var readinessChecks = 0;
    var livenessChecks = 0;
    final ready = await waitForDesktopBackend(
      isReady: () async => ++readinessChecks == 3,
      isAlive: () async {
        livenessChecks++;
        return true;
      },
      timeout: const Duration(seconds: 1),
      pollInterval: Duration.zero,
    );

    expect(ready, isTrue);
    expect(readinessChecks, 3);
    expect(livenessChecks, 2);
  });

  test('a live backend that never becomes ready still times out', () async {
    await expectLater(
      waitForDesktopBackend(
        isReady: () async => false,
        isAlive: () async => true,
        timeout: const Duration(milliseconds: 10),
        pollInterval: const Duration(milliseconds: 1),
      ),
      throwsA(
        isA<TimeoutException>().having(
          (error) => error.duration,
          'duration',
          const Duration(milliseconds: 10),
        ),
      ),
    );
  });

  test(
    'readiness errors are preserved instead of reported as an exit',
    () async {
      final error = StateError('invalid backend response');

      await expectLater(
        waitForDesktopBackend(
          isReady: () async => throw error,
          isAlive: () async => false,
        ),
        throwsA(same(error)),
      );
    },
  );
}
