import 'dart:async';

final class OhosCoreRecovery {
  static const _retryDelays = [
    Duration(seconds: 2),
    Duration(seconds: 4),
    Duration(seconds: 8),
    Duration(seconds: 16),
    Duration(seconds: 32),
  ];

  final Future<bool> Function() recover;
  final bool Function() shouldRecover;
  final Future<bool> Function() canRecover;
  final void Function(String event) record;
  Timer? _retryTimer;
  bool _foreground = false;
  bool _recovering = false;
  bool _disposed = false;

  OhosCoreRecovery({
    required this.recover,
    required this.shouldRecover,
    required this.record,
    Future<bool> Function()? canRecover,
  }) : canRecover = canRecover ?? (() async => true);

  void request() {
    if (_disposed || _retryTimer != null || _recovering) return;
    record('recovery_requested');
    _schedule(0);
  }

  void setForeground(bool foreground) {
    _foreground = foreground;
  }

  void _schedule(int attempt) {
    _retryTimer = Timer(_retryDelays[attempt], () {
      _retryTimer = null;
      unawaited(_attemptRecovery(attempt));
    });
  }

  Future<void> _attemptRecovery(int attempt) async {
    _recovering = true;
    try {
      // A failed launch can mark the native session inactive during cleanup.
      final eligible =
          shouldRecover() &&
          (attempt > 0 ||
              await Future.sync(canRecover).onError((_, _) => false));
      if (_disposed) return;
      if (!eligible || !shouldRecover()) {
        record('recovery_cancelled');
        return;
      }
      if (!_foreground) record('recovery_in_background');
      record('recovery_started');
      final restored = await Future.sync(recover).onError((_, _) => false);
      if (_disposed) return;
      record(restored ? 'recovery_succeeded' : 'recovery_failed');
      if (restored) return;
      final next = attempt + 1;
      if (next == _retryDelays.length) {
        record('recovery_exhausted');
      } else if (shouldRecover()) {
        _schedule(next);
      } else {
        record('recovery_cancelled');
      }
    } finally {
      _recovering = false;
    }
  }

  void dispose() {
    _disposed = true;
    _retryTimer?.cancel();
  }
}
