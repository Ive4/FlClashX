import 'dart:async';

Future<bool> waitForDesktopBackend({
  required Future<bool> Function() isReady,
  required Future<bool> Function() isAlive,
  Duration timeout = const Duration(seconds: 10),
  Duration pollInterval = const Duration(milliseconds: 50),
}) async {
  final stopwatch = Stopwatch()..start();
  while (stopwatch.elapsed < timeout) {
    if (await isReady()) {
      return true;
    }
    if (!await isAlive()) {
      return isReady();
    }
    final remaining = timeout - stopwatch.elapsed;
    if (remaining <= Duration.zero) {
      break;
    }
    await Future<void>.delayed(
      pollInterval < remaining ? pollInterval : remaining,
    );
  }
  throw TimeoutException('Desktop backend did not start', timeout);
}
