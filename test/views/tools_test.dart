import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/core/controller.dart';
import 'package:fl_clash/core/engine.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/state.dart';
import 'package:fl_clash/views/navigation.dart';
import 'package:fl_clash/views/tools.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';

import '../helpers/test_app.dart';

class _DualCoreController extends Mock implements CoreController {}

void main() {
  testWidgets('settings offers Go and Rust when both backends are available', (
    tester,
  ) async {
    final core = _DualCoreController();
    for (final engine in CoreEngine.values) {
      when(() => core.isEngineAvailable(engine)).thenAnswer((_) async => true);
    }
    final container = ProviderContainer(
      overrides: [
        coreHandlerProvider.overrideWithValue(core),
        moreToolsSelectorStateProvider.overrideWith(
          (_) => const MoreToolsSelectorState(navigationItems: []),
        ),
        currentNavigationItemsStateProvider.overrideWith(
          (_) => const NavigationItemsState(value: []),
        ),
      ],
    );
    addTearDown(container.dispose);
    globalState.container = container;
    await tester.pumpWidget(
      UncontrolledProviderScope(
        container: container,
        child: const TestApp(child: ToolsView()),
      ),
    );
    await tester.pumpAndSettle();

    final selection = find.text(currentAppLocalizations.coreSelection);
    expect(selection, findsOneWidget);
    await tester.tap(selection);
    await tester.pumpAndSettle();
    expect(find.text(CoreEngine.rust.label), findsOneWidget);
    expect(container.read(appSettingProvider).coreEngine, CoreEngine.go);
  });

  testWidgets(
    'Tools uses the original access-control entry without advanced routing',
    (tester) async {
      final container = ProviderContainer(
        overrides: [
          moreToolsSelectorStateProvider.overrideWith(
            (_) => const MoreToolsSelectorState(navigationItems: []),
          ),
          currentNavigationItemsStateProvider.overrideWith(
            (_) => const NavigationItemsState(value: []),
          ),
        ],
      );
      addTearDown(container.dispose);
      globalState.container = container;
      await tester.pumpWidget(
        UncontrolledProviderScope(
          container: container,
          child: const TestApp(child: ToolsView()),
        ),
      );
      await tester.pumpAndSettle();
      final supported =
          system.isAndroid ||
          system.isOhos ||
          system.isWindows ||
          system.isMacOS;
      expect(
        find.text(currentAppLocalizations.accessControl),
        supported ? findsOneWidget : findsNothing,
      );
      expect(
        container.read(vpnSettingProvider).accessControlProps.enable,
        isFalse,
      );
      expect(
        container.read(networkSettingProvider).toJson().keys,
        isNot(contains('applicationProxyEnabled')),
      );
    },
  );

  testWidgets('Tools selects the existing desktop access control destination', (
    tester,
  ) async {
    final items = navigation.getItems().where(
      (item) => item.label == PageLabel.accessControl,
    );
    if (!system.isWindows && !system.isMacOS) {
      expect(items, isEmpty);
      return;
    }
    expect(items.single.modes, [NavigationItemMode.desktop]);
    final container = ProviderContainer(
      overrides: [
        moreToolsSelectorStateProvider.overrideWith(
          (_) => const MoreToolsSelectorState(navigationItems: []),
        ),
        currentNavigationItemsStateProvider.overrideWith(
          (_) => NavigationItemsState(value: items.toList()),
        ),
      ],
    );
    addTearDown(container.dispose);
    globalState.container = container;
    await tester.pumpWidget(
      UncontrolledProviderScope(
        container: container,
        child: const TestApp(child: ToolsView()),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text(currentAppLocalizations.accessControl));
    expect(container.read(currentPageLabelProvider), PageLabel.accessControl);
  });
}
