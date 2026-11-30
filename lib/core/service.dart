import 'dart:async';
import 'dart:io';

import 'package:fl_clash/common/constant.dart';
import 'package:fl_clash/common/path.dart';
import 'package:fl_clash/common/system.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/core.dart';
import 'package:flutter/foundation.dart';

import 'desktop/helper_client.dart';
import 'desktop/background_client.dart';
import 'desktop/core_manifest.dart';
import 'desktop/launcher.dart';
import 'desktop/lifecycle.dart';
import 'desktop/model.dart';
import 'desktop/rpc_client.dart';
import 'desktop/transport.dart';
import 'engine.dart';
import 'event.dart';
import 'interface.dart';
import 'method.dart';
import 'spill.dart';

class CoreService extends CoreHandlerInterface {
  static CoreService? _instance;

  final DesktopCoreLifecycleController _lifecycle;
  final CoreRpcChannel _rpcClient;
  late final StreamSubscription<DesktopCoreFailure> _crashSubscription;
  Future<CoreLifecycleResult>? _closeOperation;
  CoreEngine engine = CoreEngine.go;

  Future<bool> isEngineAvailable(CoreEngine engine) async {
    return await File(appPath.coreExecutable(engine)).exists() &&
        (engine == CoreEngine.go ||
            Platform.isMacOS ||
            await CoreManifest.readCoreSha256(engine: engine) != null);
  }

  factory CoreService() {
    return _instance ??= CoreService._create();
  }

  @visibleForTesting
  static void resetInstance() {
    _instance = null;
  }

  factory CoreService._create() {
    final address = system.isWindows ? windowsPipeName : unixSocketPath;
    late final CoreService service;
    final lifecycle = DesktopCoreLifecycle(
      transportFactory: () => IpcCoreTransport(address: address),
      launcherResolver: _EngineLauncherResolver(() => service.engine),
      verifyPeerPid: system.isWindows,
    );
    service = CoreService._(
      lifecycle: lifecycle,
      rpcClient: CoreRpcClient(lifecycle.transport),
    );
    return service;
  }

  @visibleForTesting
  CoreService.forTesting({
    required DesktopCoreLifecycleController lifecycle,
    required CoreRpcChannel rpcClient,
  }) : this._(lifecycle: lifecycle, rpcClient: rpcClient);

  CoreService._({
    required DesktopCoreLifecycleController lifecycle,
    required CoreRpcChannel rpcClient,
  }) : _lifecycle = lifecycle,
       _rpcClient = rpcClient {
    _crashSubscription = _lifecycle.crashEvents.listen((failure) {
      coreEventManager.sendEvent(
        CoreEvent(
          type: CoreEventType.crash,
          data: failure.cause?.toString() ?? failure.code,
        ),
      );
    });
  }

  @override
  Future<CoreLifecycleResult> start() => _lifecycle.start();

  @override
  Future<CoreLifecycleResult> restart() => _lifecycle.restart();

  @override
  Future<CoreLifecycleResult> stop() => _lifecycle.stop();

  @override
  Future<CoreLifecycleResult> close() {
    return _closeOperation ??= _close();
  }

  Future<CoreLifecycleResult> _close() async {
    try {
      return await _lifecycle.close();
    } finally {
      await _rpcClient.close();
      await _crashSubscription.cancel();
    }
  }

  @override
  Future<T?> invokeMethod<T>({
    required CoreMethod method,
    Object? arguments,
    Duration? timeout,
    CoreResultModel? model,
  }) {
    return _rpcClient.invoke<T>(
      method: method,
      arguments: arguments,
      timeout: timeout,
      model: model,
    );
  }
}

final coreService = system.isDesktop ? CoreService() : null;

final class _EngineLauncherResolver implements DesktopCoreLauncherResolver {
  const _EngineLauncherResolver(this.readEngine);

  final CoreEngine Function() readEngine;

  @override
  Future<CoreProcessLauncher> resolve() {
    final engine = readEngine();
    return BackgroundLauncherResolver(
      HelperLauncherResolver(
        hasHelper: system.hasHelperService && !safeModeBuild,
        directLauncher: DirectCoreLauncher(
          corePath: appPath.coreExecutable(engine),
        ),
        helperLauncher: HelperLauncher(helperClient, engine: engine),
        helperReady: () => helperClient.readiness(),
      ),
      desktopBackground,
      engine: engine,
    ).resolve();
  }
}
