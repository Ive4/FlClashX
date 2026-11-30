part of '../action.dart';

@Riverpod(keepAlive: true)
class CoreAction extends _$CoreAction {
  CoreController get _core => ref.read(coreHandlerProvider);

  int _requestedRestartRevision = 0;
  Future<bool>? _restartOperation;
  Future<void>? _engineSwitchOperation;
  CoreEngine? _requestedEngine;

  @override
  void build() {}

  Future<void> initCore() async {
    final isInit = await _core.isInit;

    final version = ref.read(versionProvider);
    if (!isInit) {
      if (!await _core.init(version)) {
        throw const CoreMethodException(
          code: 'init_failed',
          message: 'Core did not complete initialization',
        );
      }
    } else {
      await ref.read(proxiesActionProvider.notifier).updateGroups();
      await ref.read(providersProvider.notifier).syncProviders();
    }
  }

  Future<void> startCore({CoreEngine? initialEngine}) async {
    ref.read(coreStopReasonProvider.notifier).value = null;
    ref.read(coreStatusProvider.notifier).value = CoreStatus.connecting;
    try {
      if (initialEngine != null) {
        final available = await _core.isEngineAvailable(initialEngine);
        if (available || initialEngine != CoreEngine.go) {
          await _core.selectEngine(available ? initialEngine : CoreEngine.go);
        }
      }
      final result = await startLifecycle();
      await _applyLifecycleResult(result);
    } catch (error) {
      ref.read(coreStatusProvider.notifier).value = CoreStatus.disconnected;
      final message = compactError(error);
      ref.read(coreStopReasonProvider.notifier).value = message;
      dialogs.showNotifier(message, level: MessageLevel.error);
    }
  }

  @protected
  Future<CoreLifecycleResult> startLifecycle() {
    return _core.start();
  }

  @protected
  Future<CoreLifecycleResult> restartLifecycle() {
    return _core.restart();
  }

  // Nothing in lib/ calls CoreController.stop(); only close() (app exit)
  // supersedes a start/restart. statusFirst lets onCrash catch a crash
  // during initCore itself (it early-returns unless status is connected).
  Future<bool> _applyLifecycleResult(
    CoreLifecycleResult result, {
    bool statusFirst = false,
  }) async {
    if (result.outcome == CoreLifecycleOutcome.superseded) {
      return false;
    }
    if (statusFirst) {
      ref.read(coreStatusProvider.notifier).value = CoreStatus.connected;
      await initCore();
    } else {
      await initCore();
      ref.read(coreStatusProvider.notifier).value = CoreStatus.connected;
    }
    return true;
  }

  Future<void> closeConnection(String id) async {
    await _core.closeConnection(id);
  }

  Future<void> closeConnections() async {
    await _core.closeConnections();
  }

  Future<void> clearDnsCacheOnNetworkChange() async {
    if (ref.read(coreStatusProvider) != CoreStatus.connected) {
      return;
    }
    try {
      await _core.clearDnsCache();
    } catch (error) {
      commonPrint.log(
        'clearDnsCache error: $error',
        logLevel: coreFailureLogLevel(error),
      );
    }
  }

  Future<void> requestGc() async {
    await _core.requestGc();
  }

  Future<void> crash() async {
    await _core.crash();
  }

  Future<void> selectEngine(CoreEngine engine) {
    _requestedEngine = engine;
    return _engineSwitchOperation ??= _switchEngine();
  }

  Future<void> _switchEngine() async {
    try {
      while (_requestedEngine != null) {
        try {
          await _restartOperation;
        } catch (_) {
          // A failed recovery must not consume the user's selection.
        }
        final target = _requestedEngine!;
        _requestedEngine = null;
        final previous = ref.read(appSettingProvider).coreEngine;
        if (target == previous ||
            !await _core.isEngineAvailable(target) ||
            _requestedEngine != null) {
          continue;
        }
        await _switchToEngine(target, previous);
      }
    } finally {
      _engineSwitchOperation = null;
    }
  }

  Future<void> _switchToEngine(CoreEngine target, CoreEngine previous) async {
    final previousExecutable = _core.desktopExecutablePath;
    var restartForRollback = previousExecutable == null;
    try {
      await _core.selectEngine(target);
      final executable = _core.desktopExecutablePath;
      if (executable != null &&
          executable != previousExecutable &&
          !system.hasHelperService &&
          !ref.read(safeModeProvider) &&
          ref.read(patchClashConfigProvider).tun.enable &&
          await system.authorizeCore(coreExecutablePath: executable) ==
              AuthorizeCode.error) {
        throw CoreMethodException(
          code: 'core_switch_unauthorized',
          message: currentAppLocalizations.tunAuthorizationFailed,
        );
      }
      restartForRollback = true;
      if (!await restartCore()) {
        throw CoreMethodException(
          code: 'core_switch_failed',
          message:
              ref.read(coreStopReasonProvider) ??
              currentAppLocalizations.coreSwitchFailed,
        );
      }
      final config = ref.read(configProvider);
      final saved = await preferences.saveConfig(
        config.copyWith(
          appSettingProps: config.appSettingProps.copyWith(coreEngine: target),
        ),
      );
      if (!saved) {
        throw CoreMethodException(
          code: 'core_switch_save_failed',
          message: currentAppLocalizations.coreSwitchFailed,
        );
      }
      ref
          .read(appSettingProvider.notifier)
          .update((state) => state.copyWith(coreEngine: target));
    } catch (error) {
      try {
        await _core.selectEngine(previous);
        if (restartForRollback) {
          await restartCore();
        }
      } catch (recoveryError) {
        commonPrint.log(
          compactError(recoveryError),
          logLevel: coreFailureLogLevel(recoveryError),
        );
      }
      dialogs.showNotifier(compactError(error), level: MessageLevel.error);
    }
  }

  Future<bool> restartCore() {
    _requestedRestartRevision++;
    final activeOperation = _restartOperation;
    if (activeOperation != null) {
      return activeOperation;
    }

    final operation = _runRestartWorker();
    _restartOperation = operation;
    return operation;
  }

  Future<bool> _runRestartWorker() async {
    final setup = ref.read(setupActionProvider.notifier);
    var authorizedNow = false;
    try {
      ref.read(coreStopReasonProvider.notifier).value = null;
      ref.read(coreStatusProvider.notifier).value = CoreStatus.connecting;
      if (ref.read(patchClashConfigProvider).tun.enable) {
        authorizedNow = !await setup.requestAdmin(true);
      }
      final result = await restartLifecycle();
      if (!await _applyLifecycleResult(result, statusFirst: true)) {
        if (authorizedNow) setup._forgetTunAuthorization();
        return false;
      }

      var appliedRevision = 0;
      var applied = true;
      while (appliedRevision < _requestedRestartRevision) {
        final revision = _requestedRestartRevision;
        if (setup.wantsRunning) {
          applied = await setup.setRunning(true, initialize: true);
        } else {
          applied = await setup.applyProfile(force: true);
        }
        appliedRevision = revision;
      }
      return applied;
    } catch (error) {
      if (authorizedNow) setup._forgetTunAuthorization();
      ref.read(coreStatusProvider.notifier).value = CoreStatus.disconnected;
      ref.read(coreStopReasonProvider.notifier).value = compactError(error);
      rethrow;
    } finally {
      _restartOperation = null;
    }
  }
}
