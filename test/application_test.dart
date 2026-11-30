import 'dart:io';

import 'package:fl_clash/application.dart';
import 'package:fl_clash/common/app_localizations.dart';
import 'package:fl_clash/common/app_ports.dart';
import 'package:fl_clash/common/constant.dart';
import 'package:fl_clash/core/controller.dart';
import 'package:fl_clash/core/interface.dart';
import 'package:fl_clash/l10n/l10n.dart';
import 'package:fl_clash/manager/hotkey_manager.dart';
import 'package:fl_clash/manager/lightweight_manager.dart';
import 'package:fl_clash/manager/manager.dart';
import 'package:fl_clash/manager/ui_memory_manager.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/state.dart';
import 'package:fl_clash/ui/ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'helpers/test_database_providers.dart';
import 'helpers/test_profiles.dart';

const _leaf = SizedBox.shrink();
const _contentKey = ValueKey('startup-content');

class _StartupCore extends Fake implements CoreHandlerInterface {}

class _StartupWindow extends Fake implements WindowPort {
  @override
  Future<double?> setBlur({
    required bool enabled,
    required Brightness brightness,
    required Color tint,
  }) async => null;
}

class _StartupSystemAction extends SystemAction {
  @override
  Future<void> updateTray() async {}
}

class _StartupStoreAction extends StoreAction {
  @override
  void savePreferencesDebounce() {}
}

Widget? _childOf(Widget widget) {
  return switch (widget) {
    AppEnvManager(:final child) => child,
    LocaleManager(:final child) => child,
    StatusManager(:final child) => child,
    ThemeManager(:final child) => child,
    WindowManager(:final child) => child,
    TrayManager(:final child) => child,
    HotKeyManager(:final child) => child,
    ProxyManager(:final child) => child,
    AndroidManager(:final child) => child,
    TileManager(:final child) => child,
    AppStateManager(:final child) => child,
    LightweightManager(:final child) => child,
    CoreManager(:final child) => child,
    ConnectivityManager(:final child) => child,
    WindowHeaderContainer(:final child) => child,
    VpnManager(:final child) => child,
    _ => null,
  };
}

List<Type> _chainFrom(Widget root) {
  final types = <Type>[];
  Widget? current = root;
  while (current != null && current is! SizedBox) {
    types.add(current.runtimeType);
    current = _childOf(current);
  }
  return types;
}

Widget? _innermostChildOf(Widget root) {
  Widget? current = root;
  Widget? previous;
  while (current != null && current is! SizedBox) {
    previous = current;
    current = _childOf(current);
  }
  return current ?? previous;
}

Widget _stack({required bool isDesktop}) {
  return buildManagerStack(
    isDesktop: isDesktop,
    onConnectivityChanged: (_) async {},
    child: _leaf,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(() async {
    await AppLocalizations.load(const Locale('en'));
  });

  testWidgets(
    'the production desktop builder mounts its navigator and content from zero size',
    (tester) async {
      const windowSize = Size(900, 600);
      const windowChannel = MethodChannel('window');
      const trayChannel = MethodChannel('tray');
      const proxyChannel = MethodChannel('proxy');
      const connectivityChannel = MethodChannel(
        'dev.fluttercommunity.plus/connectivity',
      );
      const connectivityEvents = MethodChannel(
        'dev.fluttercommunity.plus/connectivity_status',
      );
      final messenger = tester.binding.defaultBinaryMessenger;
      final previousWindow = windowPort;
      final previousAttach = globalState.isAttach;
      globalState.isAttach = false;
      windowPort = _StartupWindow();
      tester.view.physicalSize = windowSize;
      tester.view.devicePixelRatio = 1;
      final container = ProviderContainer(
        overrides: [
          safeModeProvider.overrideWithValue(true),
          coreHandlerProvider.overrideWithValue(
            CoreController.scoped(_StartupCore()),
          ),
          profilesProvider.overrideWith(TestProfiles.new),
          iconSetsProvider.overrideWith(TestIconSets.new),
          globalRulesProvider.overrideWith(TestGlobalRules.new),
          systemActionProvider.overrideWith(_StartupSystemAction.new),
          storeActionProvider.overrideWith(_StartupStoreAction.new),
        ],
      );
      globalState.container = container;
      messenger
        ..setMockMethodCallHandler(windowChannel, (call) async {
          return switch (call.method) {
            'isVisible' => true,
            'isMinimized' ||
            'isAlwaysOnTop' ||
            'isMaximized' ||
            'isFullScreen' => false,
            _ => null,
          };
        })
        ..setMockMethodCallHandler(trayChannel, (_) async => true)
        ..setMockMethodCallHandler(proxyChannel, (_) async => true)
        ..setMockMethodCallHandler(
          connectivityChannel,
          (_) async => <String>['none'],
        )
        ..setMockMethodCallHandler(connectivityEvents, (_) async => null);
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox.shrink());
        container.dispose();
        windowPort = previousWindow;
        globalState.isAttach = previousAttach;
        messenger
          ..setMockMethodCallHandler(windowChannel, null)
          ..setMockMethodCallHandler(trayChannel, null)
          ..setMockMethodCallHandler(proxyChannel, null)
          ..setMockMethodCallHandler(connectivityChannel, null)
          ..setMockMethodCallHandler(connectivityEvents, null);
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });
      final builtSizes = <Size>[];
      expect(container.read(viewSizeProvider), Size.zero);

      await tester.pumpWidget(
        UncontrolledProviderScope(
          container: container,
          child: Consumer(
            builder: (_, ref, _) {
              final themeProps = ref.watch(themeSettingProvider);
              return MaterialApp(
                debugShowCheckedModeBanner: false,
                navigatorKey: globalState.navigatorKey,
                onNavigationNotification: (_) => true,
                locale: const Locale('en'),
                localizationsDelegates: const [
                  AppLocalizations.delegate,
                  AppUiLocalizations.delegate,
                  ...GlobalMaterialLocalizations.delegates,
                ],
                supportedLocales: AppLocalizations.delegate.supportedLocales,
                builder: (_, child) => UiMemoryManager(
                  child: ThemeCrossFade(
                    child: buildManagerStack(
                      isDesktop: true,
                      onConnectivityChanged: (_) async {},
                      child: RemoteFocusAdapter(enabled: false, child: child!),
                    ),
                  ),
                ),
                scrollBehavior: const BaseScrollBehavior(),
                title: appName,
                themeMode: themeProps.themeMode,
                theme: watchAppTheme(ref, Brightness.light),
                darkTheme: watchAppTheme(ref, Brightness.dark),
                themeAnimationStyle: AnimationStyle.noAnimation,
                home: KeyboardInsetHold(
                  child: Consumer(
                    builder: (_, ref, _) {
                      final size = ref.watch(viewSizeProvider);
                      builtSizes.add(size);
                      return size.isEmpty
                          ? const SizedBox.shrink()
                          : const ColoredBox(
                              key: _contentKey,
                              color: Color(0xFF00FF00),
                            );
                    },
                  ),
                ),
              );
            },
          ),
        ),
      );

      expect(tester.takeException(), isNull);
      expect(globalState.navigatorKey.currentContext, isNotNull);
      expect(builtSizes.first, Size.zero);
      expect(find.byKey(_contentKey), findsNothing);
      expect(container.read(viewSizeProvider), windowSize);

      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(globalState.navigatorKey.currentContext, isNotNull);
      expect(container.read(viewSizeProvider), windowSize);
      expect(builtSizes.last, windowSize);
      expect(find.byKey(_contentKey), findsOneWidget);
      expect(find.byType(WindowHeader), findsOneWidget);
      expect(find.byType(WindowHeaderActions), findsOneWidget);
      expect(
        tester.getRect(find.byKey(_contentKey)),
        const Rect.fromLTRB(0, 32, 900, 600),
      );
      expect(find.byType(ErrorWidget), findsNothing);
      expect(container.read(initProvider), isFalse);
      expect(globalState.isAttach, isFalse);
    },
    skip: !Platform.isWindows,
  );

  test('the desktop manager stack nests in ownership order', () {
    expect(_chainFrom(_stack(isDesktop: true)), [
      AppEnvManager,
      LocaleManager,
      StatusManager,
      ThemeManager,
      WindowManager,
      TrayManager,
      HotKeyManager,
      ProxyManager,
      AppStateManager,
      LightweightManager,
      CoreManager,
      ConnectivityManager,
      WindowHeaderContainer,
    ]);
  });

  test('the mobile manager stack nests in ownership order', () {
    expect(_chainFrom(_stack(isDesktop: false)), [
      AppEnvManager,
      LocaleManager,
      StatusManager,
      ThemeManager,
      AndroidManager,
      TileManager,
      AppStateManager,
      LightweightManager,
      CoreManager,
      ConnectivityManager,
      VpnManager,
    ]);
  });

  test('desktop-only managers never appear on mobile', () {
    final mobile = _chainFrom(_stack(isDesktop: false));

    expect(
      mobile,
      isNot(
        anyOf(
          contains(WindowManager),
          contains(TrayManager),
          contains(HotKeyManager),
          contains(ProxyManager),
          contains(WindowHeaderContainer),
        ),
      ),
    );
  });

  test('mobile-only managers never appear on desktop', () {
    final desktop = _chainFrom(_stack(isDesktop: true));

    expect(
      desktop,
      isNot(
        anyOf(
          contains(AndroidManager),
          contains(TileManager),
          contains(VpnManager),
        ),
      ),
    );
  });

  test('Core is mounted before the connectivity callback can fire', () {
    for (final isDesktop in [true, false]) {
      final chain = _chainFrom(_stack(isDesktop: isDesktop));

      expect(
        chain.indexOf(CoreManager),
        lessThan(chain.indexOf(ConnectivityManager)),
        reason: 'connectivity changes read Core-backed state',
      );
    }
  });

  test('the app content stays the innermost child', () {
    for (final isDesktop in [true, false]) {
      expect(
        _innermostChildOf(_stack(isDesktop: isDesktop)),
        same(_leaf),
        reason: 'every manager must wrap the app content, not replace it',
      );
    }
  });
}
