import 'dart:async';

import 'package:fl_clash/bootstrap.dart';
import 'package:fl_clash/common/constant.dart';
import 'package:fl_clash/core/desktop/background_client.dart';
import 'package:fl_clash/core/engine.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/state.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';

import 'helpers/preferences.dart';

class _StartupCoreAction extends CoreAction {
  int starts = 0;

  @override
  Future<void> startCore({CoreEngine? initialEngine}) async {
    starts++;
    ref.read(coreStatusProvider.notifier).value = CoreStatus.connected;
  }
}

class _StartupSetupAction extends SetupAction {
  final entered = Completer<void>();
  final gate = Completer<void>();
  int initializations = 0;

  @override
  void build() {}

  @override
  Future<void> initStatus() async {
    initializations++;
    if (!entered.isCompleted) {
      entered.complete();
    }
    await gate.future;
  }
}

class _StartupCommonAction extends CommonAction {
  @override
  Future<bool> autoCheckUpdate() async => false;
}

class _StartupSystemAction extends SystemAction {
  @override
  Future<void> updateTray() async {}
}

class _StartupResourcesAction extends ResourcesAction {
  @override
  Future<void> autoUpdate() async {}
}

typedef _UpdateCall = ({
  bool initialized,
  bool attached,
  bool recoverMissingEnabled,
});

class _StartupProfilesAction extends ProfilesAction {
  final List<_UpdateCall> calls = [];
  Completer<void>? gate;
  TimeoutException? failure;

  @override
  Future<void> autoUpdateProfiles({bool recoverMissingEnabled = false}) async {
    calls.add((
      initialized: ref.read(initProvider),
      attached: globalState.isAttach,
      recoverMissingEnabled: recoverMissingEnabled,
    ));
    await gate?.future;
    final error = failure;
    if (error != null) {
      throw error;
    }
  }
}

void main() {
  final binding = TestWidgetsFlutterBinding.ensureInitialized();
  const windowChannel = MethodChannel('window');
  late ProviderContainer container;
  late _StartupCoreAction core;
  late _StartupSetupAction setup;
  late _StartupProfilesAction profiles;
  late bool previousAttach;
  late bool previousRestorePending;
  late String? previousLastConfigMd5;
  Future<void>? attachOperation;

  setUp(() async {
    await mockPreferences();
    previousAttach = globalState.isAttach;
    previousRestorePending = desktopBackground.restorePending;
    previousLastConfigMd5 = globalState.lastConfigMd5;
    globalState.isAttach = false;
    desktopBackground.restorePending = false;
    attachOperation = null;
    core = _StartupCoreAction();
    setup = _StartupSetupAction();
    profiles = _StartupProfilesAction();
    container = ProviderContainer(
      overrides: [
        safeModeProvider.overrideWithValue(true),
        appSettingProvider.overrideWithBuild(
          (_, _) => const AppSettingProps(
            acceptedDisclaimerVersion: disclaimerVersion,
          ),
        ),
        coreActionProvider.overrideWith(() => core),
        setupActionProvider.overrideWith(() => setup),
        commonActionProvider.overrideWith(_StartupCommonAction.new),
        systemActionProvider.overrideWith(_StartupSystemAction.new),
        resourcesActionProvider.overrideWith(_StartupResourcesAction.new),
        profilesActionProvider.overrideWith(() => profiles),
      ],
    );
    globalState.container = container;
    binding.defaultBinaryMessenger.setMockMethodCallHandler(
      windowChannel,
      (call) async => call.method == 'isVisible' ? true : null,
    );
  });

  tearDown(() async {
    if (!setup.gate.isCompleted) {
      setup.gate.complete();
    }
    final updateGate = profiles.gate;
    if (updateGate != null && !updateGate.isCompleted) {
      updateGate.complete();
    }
    await attachOperation;
    await pumpEventQueue();
    container.dispose();
    globalState.isAttach = previousAttach;
    globalState.lastConfigMd5 = previousLastConfigMd5;
    desktopBackground.restorePending = previousRestorePending;
    binding.defaultBinaryMessenger.setMockMethodCallHandler(
      windowChannel,
      null,
    );
  });

  test(
    'subscription updates wait until startup and attach are complete',
    () async {
      var attached = false;
      attachOperation = bootstrap.attach().then((_) {
        attached = true;
      });
      await pumpEventQueue();

      expect(setup.entered.isCompleted, isTrue);
      expect(core.starts, 1);
      expect(container.read(coreStatusProvider), CoreStatus.connected);
      expect(container.read(initProvider), isFalse);
      expect(globalState.isAttach, isFalse);
      expect(attached, isFalse);
      expect(profiles.calls, isEmpty);

      setup.gate.complete();
      await attachOperation;

      expect(attached, isTrue);
      expect(container.read(initProvider), isTrue);
      expect(globalState.isAttach, isTrue);
      expect(profiles.calls, [
        (initialized: true, attached: true, recoverMissingEnabled: true),
      ]);
    },
  );

  test('a hanging subscription update does not hold attach open', () async {
    setup.gate.complete();
    final updateGate = Completer<void>();
    profiles.gate = updateGate;
    var attached = false;
    attachOperation = bootstrap.attach().then((_) {
      attached = true;
    });
    await pumpEventQueue();

    expect(profiles.calls, hasLength(1));
    expect(updateGate.isCompleted, isFalse);
    expect(attached, isTrue);
    expect(container.read(initProvider), isTrue);
    expect(globalState.isAttach, isTrue);
    expect(container.read(coreStatusProvider), CoreStatus.connected);
  });

  test('a subscription timeout does not escape or undo startup', () async {
    setup.gate.complete();
    profiles.failure = TimeoutException('subscription unavailable');
    globalState.lastConfigMd5 = 'cached-config';

    attachOperation = bootstrap.attach();
    await expectLater(attachOperation, completes);
    await pumpEventQueue();

    expect(profiles.calls, [
      (initialized: true, attached: true, recoverMissingEnabled: true),
    ]);
    expect(core.starts, 1);
    expect(setup.initializations, 1);
    expect(container.read(coreStatusProvider), CoreStatus.connected);
    expect(container.read(initProvider), isTrue);
    expect(globalState.isAttach, isTrue);
    expect(globalState.lastConfigMd5, 'cached-config');
  });

  test(
    'attaching again does not repeat startup or subscription updates',
    () async {
      setup.gate.complete();
      attachOperation = bootstrap.attach();
      await attachOperation;

      await bootstrap.attach();
      await bootstrap.attach();
      await pumpEventQueue();

      expect(core.starts, 1);
      expect(setup.initializations, 1);
      expect(profiles.calls, [
        (initialized: true, attached: true, recoverMissingEnabled: true),
      ]);
    },
  );
}
