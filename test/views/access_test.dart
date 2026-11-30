import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/l10n/l10n.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/action.dart';
import 'package:fl_clash/providers/app.dart';
import 'package:fl_clash/providers/config.dart';
import 'package:fl_clash/providers/database.dart';
import 'package:fl_clash/providers/state.dart';
import 'package:fl_clash/state.dart';
import 'package:fl_clash/ui/icons/icons.dart';
import 'package:fl_clash/views/access.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';

import '../helpers/glyph_finders.dart';
import '../helpers/test_app.dart';
import '../helpers/test_profiles.dart';

Package _package(
  String name, {
  String? label,
  bool system = false,
  bool internet = true,
  int lastUpdateTime = 0,
}) {
  return Package(
    packageName: name,
    label: label ?? name.split('.').last,
    system: system,
    internet: internet,
    lastUpdateTime: lastUpdateTime,
  );
}

final _packages = [
  _package('com.example.browser', label: 'Browser'),
  _package('com.example.chat', label: 'Chat'),
  _package('com.android.settings', label: 'Settings', system: true),
  _package('com.example.offline', label: 'Offline', internet: false),
];

class _TestSystemAction extends SystemAction {
  bool installedAppsPermissionGranted = true;
  bool grantOnRequest = true;
  int requestCount = 0;
  int loadCount = 0;
  int permissionCheckCount = 0;
  bool failLoading = false;
  PlatformException? scanError;
  List<String> chinaPackages = const [];
  List<Package> grantedPackages = const [];

  @override
  Future<List<String>> getChinaPackageNames() async {
    if (scanError case final error?) throw error;
    return chinaPackages;
  }

  @override
  Future<List<Package>> getPackages() async {
    loadCount++;
    if (failLoading) throw StateError('Application query failed');
    if (installedAppsPermissionGranted && grantedPackages.isNotEmpty) {
      ref.read(packagesProvider.notifier).value = grantedPackages;
    }
    return ref.read(packagesProvider);
  }

  @override
  Future<bool> isInstalledAppsPermissionGranted() async {
    permissionCheckCount++;
    return installedAppsPermissionGranted;
  }

  @override
  Future<bool> requestInstalledAppsPermission() async {
    requestCount++;
    installedAppsPermissionGranted = grantOnRequest;
    return grantOnRequest;
  }
}

Future<void> openBarMenu(WidgetTester tester) async {
  await tester.tap(
    find.descendant(
      of: find.byType(AppBar),
      matching: find.byGlyph(AppGlyphs.more),
    ),
  );
  await tester.pumpAndSettle();
}

Finder accessMenuItem(String text) => find.descendant(
  of: find.byType(CommonPopupMenu),
  matching: find.text(text),
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late ProviderContainer container;
  late _TestSystemAction systemAction;
  late Map<int, ClashConfig> profileConfigs;

  setUp(() {
    systemAction = _TestSystemAction();
    profileConfigs = {};
    container = ProviderContainer(
      overrides: [
        profilesProvider.overrideWith(TestProfiles.new),
        systemActionProvider.overrideWith(() => systemAction),
        clashConfigProvider.overrideWith(
          (_, id) async => profileConfigs[id] ?? const ClashConfig(),
        ),
      ],
    );
    globalState.container = container;
    container.read(packagesProvider.notifier).value = _packages;
  });

  tearDown(() => container.dispose());

  void seedAccessControl(AccessControlProps props) {
    container.read(vpnSettingProvider.notifier).value = const VpnProps()
        .copyWith(accessControlProps: props);
  }

  Future<void> pumpAccessView(
    WidgetTester tester, {
    bool isOhos = false,
  }) async {
    tester.view.physicalSize = const Size(1400, 1400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    container
        .read(viewSizeProvider.notifier)
        .update((_) => const Size(1400, 1400));

    await tester.pumpWidget(
      UncontrolledProviderScope(
        container: container,
        child: TestApp(
          withStatusManager: true,
          child: AccessView(isOhos: isOhos, isDesktop: false),
        ),
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 301));
  }

  Future<void> teardownView(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox.shrink());
  }

  Future<void> runMenuAction(WidgetTester tester, String label) async {
    await openBarMenu(tester);
    await tester.tap(accessMenuItem(AppLocalizations.current.action));
    await tester.pumpAndSettle();
    await tester.tap(accessMenuItem(label));
    await tester.pumpAndSettle();
  }

  group('visible package list', () {
    testWidgets(
      'HarmonyOS offers process lookup for an undiscovered app list',
      (tester) async {
        container.read(packagesProvider.notifier).value = [];
        await pumpAccessView(tester, isOhos: true);
        expect(find.text('Find process'), findsOneWidget);
        await tester.tap(find.text('Find process'));
        await tester.pump();
        expect(
          container.read(patchClashConfigProvider).findProcessMode,
          FindProcessMode.always,
        );
        expect(find.text('Find process'), findsNothing);
        await teardownView(tester);
      },
    );

    testWidgets('shows a query failure instead of an empty app list', (
      tester,
    ) async {
      container.read(packagesProvider.notifier).value = [];
      systemAction.failLoading = true;
      await pumpAccessView(tester);
      expect(find.textContaining('Application query failed'), findsOneWidget);
      await teardownView(tester);
    });

    testWidgets('hides system and offline apps by default', (tester) async {
      seedAccessControl(const AccessControlProps(enable: true));

      await pumpAccessView(tester);

      expect(find.text('Browser'), findsOneWidget);
      expect(find.text('Chat'), findsOneWidget);
      expect(find.text('Settings'), findsNothing);
      expect(find.text('Offline'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('shows system apps once the filter is disabled', (
      tester,
    ) async {
      seedAccessControl(
        const AccessControlProps(enable: true, isFilterSystemApp: false),
      );

      await pumpAccessView(tester);

      expect(find.text('Settings'), findsOneWidget);
      expect(find.text('Offline'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('shows offline apps once the internet filter is disabled', (
      tester,
    ) async {
      seedAccessControl(
        const AccessControlProps(enable: true, isFilterNonInternetApp: false),
      );

      await pumpAccessView(tester);

      expect(find.text('Offline'), findsOneWidget);
      expect(find.text('Settings'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('the settings sub menu shows system apps from a check', (
      tester,
    ) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);
      final l10n = AppLocalizations.current;
      Finder inMenu(Finder finder) =>
          find.descendant(of: find.byType(CommonPopupMenu), matching: finder);

      await openBarMenu(tester);
      await tester.tap(inMenu(find.text(l10n.settings)).last);
      await tester.pumpAndSettle();
      expect(inMenu(find.text(l10n.source)), findsOneWidget);
      await tester.tap(inMenu(find.text(l10n.systemApp)));
      await tester.pumpAndSettle();

      final state = container.read(accessControlStateProvider);
      expect(state.isFilterSystemApp, isFalse);
      expect(state.isFilterNonInternetApp, isTrue);
      expect(find.byType(CommonPopupMenu), findsNothing);
      expect(find.text('Settings'), findsOneWidget);

      await teardownView(tester);
    });

    testWidgets('the settings sub menu switches the mode', (tester) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);
      final l10n = AppLocalizations.current;
      Finder inMenu(Finder finder) =>
          find.descendant(of: find.byType(CommonPopupMenu), matching: finder);

      await openBarMenu(tester);
      await tester.tap(inMenu(find.text(l10n.settings)).last);
      await tester.pumpAndSettle();
      await tester.tap(inMenu(find.text(l10n.whitelistMode)));
      await tester.pumpAndSettle();

      expect(
        container.read(accessControlStateProvider).mode,
        AccessControlMode.acceptSelected,
      );
      await openBarMenu(tester);
      expect(inMenu(find.text(l10n.whitelistMode)), findsOneWidget);

      await teardownView(tester);
    });

    testWidgets('sorts by name when the name sort is selected', (tester) async {
      seedAccessControl(
        const AccessControlProps(enable: true, sort: AccessSortType.name),
      );

      await pumpAccessView(tester);

      final labels = tester
          .widgetList<PackageListItem>(find.byType(PackageListItem))
          .map((item) => item.package.label)
          .toList();
      expect(labels, ['Browser', 'Chat']);

      await teardownView(tester);
    });
  });

  group('search', () {
    testWidgets('filters by label and by package name', (tester) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      container.read(queryProvider(QueryTag.access).notifier).value = 'chat';
      await tester.pump();
      expect(find.text('Chat'), findsOneWidget);
      expect(find.text('Browser'), findsNothing);

      container.read(queryProvider(QueryTag.access).notifier).value =
          'com.example.browser';
      await tester.pump();
      expect(find.text('Browser'), findsOneWidget);
      expect(find.text('Chat'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('ignores case and needs every term to match', (tester) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      container.read(queryProvider(QueryTag.access).notifier).value = 'CHAT';
      await tester.pump();
      expect(find.text('Chat'), findsOneWidget);
      expect(find.text('Browser'), findsNothing);

      container.read(queryProvider(QueryTag.access).notifier).value =
          'EXAMPLE browser';
      await tester.pump();
      expect(find.text('Browser'), findsOneWidget);
      expect(find.text('Chat'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('the app bar search field filters the list', (tester) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      await tester.tap(find.byGlyph(AppGlyphs.search));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), 'nothing matches');
      await tester.pumpAndSettle();

      expect(find.text('Browser'), findsNothing);
      expect(
        find.text(AppLocalizations.current.noSearchResults),
        findsOneWidget,
      );

      await teardownView(tester);
    });
  });

  group('selection', () {
    testWidgets('previews matching nodes and saves a single manual group', (
      tester,
    ) async {
      final home = Profile.normal(label: 'Home');
      final work = Profile.normal(label: 'Work');
      container.read(profilesProvider.notifier)
        ..put(home)
        ..put(work);
      container.read(profileRoutingProvider.notifier)
        ..toggleProfile(home.id)
        ..toggleProfile(work.id);
      profileConfigs[home.id] = const ClashConfig(
        proxyGroups: [
          ProxyGroup(
            id: 1,
            name: 'Home proxy',
            type: GroupType.Selector,
            use: ['provider'],
          ),
        ],
      );
      profileConfigs[work.id] = const ClashConfig(
        proxyGroups: [
          ProxyGroup(
            id: 2,
            name: 'Work proxy',
            type: GroupType.Selector,
            proxies: ['Hong Kong 01', 'Tokyo 01'],
          ),
        ],
      );
      await pumpAccessView(tester);
      final l = AppLocalizations.current;

      await tester.longPress(find.text('Browser'));
      await tester.pumpAndSettle();
      await tester.tap(accessMenuItem(l.applicationProxyGroups));
      await tester.pumpAndSettle();

      for (final group in ['Home proxy', 'Work proxy']) {
        await tester.tap(find.text(l.none).first);
        await tester.pumpAndSettle();
        await tester.tap(find.text(group));
        await tester.pumpAndSettle();
        if (group == 'Home proxy') {
          expect(
            find.text(l.applicationProxyProviderNodesAfterStart),
            findsOneWidget,
          );
          expect(find.text(l.applicationProxyNoMatchingNodes), findsNothing);
          expect(find.text(l.applicationProxyPreviewSelected), findsNothing);
        }
      }
      expect(find.text('Hong Kong 01'), findsOneWidget);
      expect(find.text('Tokyo 01'), findsOneWidget);
      expect(
        tester.getTopLeft(find.text(l.applicationProxyNodePreview)).dx,
        greaterThan(
          tester.getTopLeft(find.text(l.applicationProxyManualSelect)).dx,
        ),
      );
      await tester.enterText(find.byType(TextField), 'tokyo');
      await tester.pumpAndSettle();
      expect(find.text('Hong Kong 01'), findsNothing);
      expect(find.text('Tokyo 01'), findsOneWidget);
      await tester.tap(find.widgetWithText(TextButton, l.save));
      await tester.pumpAndSettle();

      final targets = container
          .read(profileRoutingProvider)
          .applicationRoutes['android:com.example.browser']!;
      expect(targets.map((target) => target.group), ['Work proxy']);
      expect(targets.single.keyword, 'tokyo');

      await tester.longPress(find.text('Browser'));
      await tester.pumpAndSettle();
      await tester.tap(accessMenuItem(l.applicationProxyGroups));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip(l.applicationProxyClearSelection));
      await tester.pumpAndSettle();
      expect(find.text('Tokyo 01'), findsNothing);
      await tester.tap(find.widgetWithText(TextButton, l.save));
      await tester.pumpAndSettle();
      expect(container.read(profileRoutingProvider).applicationRoutes, isEmpty);

      await tester.longPress(find.text('Browser'));
      await tester.pumpAndSettle();
      await tester.tap(accessMenuItem(l.applicationProxyGroups));
      await tester.pumpAndSettle();
      await tester.tap(find.text(l.applicationProxyAutoSelect));
      await tester.pumpAndSettle();
      for (final group in ['Home proxy', 'Work proxy']) {
        await tester.tap(find.text(l.none).first);
        await tester.pumpAndSettle();
        await tester.tap(find.text(group));
        await tester.pumpAndSettle();
      }
      await tester.tap(find.widgetWithText(TextButton, l.save));
      await tester.pumpAndSettle();
      final routing = container.read(profileRoutingProvider);
      expect(routing.automaticApplicationRoutes, {
        'android:com.example.browser',
      });
      expect(
        routing.applicationRoutes['android:com.example.browser']!.map(
          (t) => t.group,
        ),
        ['Home proxy', 'Work proxy'],
      );
      await teardownView(tester);
    });

    testWidgets('tapping a package adds and removes it from the list', (
      tester,
    ) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      await tester.tap(find.text('Browser'));
      await tester.pump();
      expect(container.read(accessControlStateProvider).currentList, [
        'com.example.browser',
      ]);

      await tester.tap(find.text('Browser'));
      await tester.pump();
      expect(container.read(accessControlStateProvider).currentList, isEmpty);

      await teardownView(tester);
    });

    testWidgets('the bar at the foot says access control is off and turns '
        'it on', (tester) async {
      seedAccessControl(const AccessControlProps());
      await pumpAccessView(tester);
      final l10n = AppLocalizations.current;

      expect(find.text(l10n.accessControlDisabledDesc), findsOneWidget);
      await tester.tap(find.widgetWithText(TonalButton, l10n.turnOn));
      await tester.pump();

      expect(container.read(accessControlStateProvider).enable, isTrue);
      expect(find.text(l10n.accessControlDisabledDesc), findsNothing);
      expect(find.text(l10n.accessControlNotAllowDesc), findsOneWidget);

      await teardownView(tester);
    });

    testWidgets('the bar at the foot follows the mode and counts the '
        'selected apps', (tester) async {
      seedAccessControl(
        const AccessControlProps(
          enable: true,
          rejectList: [
            'com.example.browser',
            'com.android.settings',
            'com.example.offline',
            'com.example.uninstalled',
          ],
        ),
      );
      await pumpAccessView(tester);
      final l10n = AppLocalizations.current;

      expect(find.text(l10n.accessControlNotAllowDesc), findsOneWidget);
      expect(find.text(l10n.accessControlSelectedCount(3)), findsOneWidget);

      await tester.tap(find.text('Chat'));
      await tester.pump();
      expect(find.text(l10n.accessControlSelectedCount(4)), findsOneWidget);

      container.read(queryProvider(QueryTag.access).notifier).value = 'chat';
      await tester.pumpAndSettle();
      expect(find.text('Browser'), findsNothing);
      expect(find.text(l10n.accessControlSelectedCount(4)), findsOneWidget);

      container
          .read(accessControlStateProvider.notifier)
          .update(
            (state) => state.copyWith(mode: AccessControlMode.acceptSelected),
          );
      await tester.pump();
      expect(find.text(l10n.accessControlAllowDesc), findsOneWidget);
      expect(find.text(l10n.accessControlSelectedCount(0)), findsOneWidget);

      await teardownView(tester);
    });

    testWidgets('select all stands beside search, then folds for save', (
      tester,
    ) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      expect(
        find.ancestor(
          of: find.byTooltip('Select all'),
          matching: find.ancestor(
            of: find.byTooltip('Search'),
            matching: find.byType(TonalButtonGroup),
          ),
        ),
        findsOneWidget,
      );
      await tester.tap(find.byTooltip('Select all'));
      await tester.pumpAndSettle();
      expect(
        [...container.read(accessControlStateProvider).currentList]..sort(),
        ['com.example.browser', 'com.example.chat'],
      );

      expect(find.byTooltip('Save'), findsOneWidget);
      expect(find.byTooltip('Deselect all'), findsNothing);
      await openBarMenu(tester);
      await tester.tap(find.text('Deselect all'));
      await tester.pumpAndSettle();
      expect(container.read(accessControlStateProvider).currentList, isEmpty);

      await teardownView(tester);
    });

    testWidgets('the bar menu turns access control on and off in a section', (
      tester,
    ) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);
      final l10n = AppLocalizations.current;
      Finder inMenu(Finder finder) =>
          find.descendant(of: find.byType(CommonPopupMenu), matching: finder);
      Finder checkOn(String label) => inMenu(
        find.descendant(
          of: find.ancestor(of: find.text(label), matching: find.byType(Row)),
          matching: find.byGlyph(AppGlyphs.check),
        ),
      );

      await openBarMenu(tester);
      expect(inMenu(find.text(l10n.accessControl)), findsOneWidget);
      expect(inMenu(find.text(l10n.blacklistMode)), findsOneWidget);
      expect(checkOn(l10n.turnOn), findsOneWidget);
      expect(checkOn(l10n.turnOff), findsNothing);

      await tester.tap(inMenu(find.text(l10n.turnOff)));
      await tester.pumpAndSettle();
      expect(container.read(accessControlStateProvider).enable, isFalse);

      await openBarMenu(tester);
      expect(checkOn(l10n.turnOn), findsNothing);
      expect(checkOn(l10n.turnOff), findsOneWidget);

      await tester.tap(inMenu(find.text(l10n.turnOn)));
      await tester.pumpAndSettle();
      expect(container.read(accessControlStateProvider).enable, isTrue);

      await teardownView(tester);
    });

    testWidgets('searching selects then clears only the matching apps', (
      tester,
    ) async {
      const hidden = ['com.example.browser', 'com.android.settings'];
      seedAccessControl(
        const AccessControlProps(enable: true, rejectList: hidden),
      );
      await pumpAccessView(tester);

      await tester.tap(find.byTooltip('Search'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), 'chat');
      await tester.pumpAndSettle();

      await tester.tap(find.byTooltip('Select all'));
      await tester.pumpAndSettle();
      expect(container.read(accessControlStateProvider).currentList, [
        ...hidden,
        'com.example.chat',
      ]);

      await tester.tap(find.byTooltip('Deselect all'));
      await tester.pumpAndSettle();
      expect(container.read(accessControlStateProvider).currentList, hidden);

      await teardownView(tester);
    });

    testWidgets('selection targets the accept list in accept mode', (
      tester,
    ) async {
      seedAccessControl(
        const AccessControlProps(
          enable: true,
          mode: AccessControlMode.acceptSelected,
        ),
      );
      await pumpAccessView(tester);

      await tester.tap(find.text('Chat'));
      await tester.pump();

      final state = container.read(accessControlStateProvider);
      expect(state.acceptList, ['com.example.chat']);
      expect(state.rejectList, isEmpty);

      await teardownView(tester);
    });
  });

  testWidgets('asks for the app list and permission on every Android entry', (
    tester,
  ) async {
    systemAction.grantedPackages = [
      ..._packages,
      _package('com.example.fresh', label: 'Fresh'),
    ];
    seedAccessControl(const AccessControlProps(enable: true));

    await pumpAccessView(tester);

    expect(systemAction.loadCount, 1);
    expect(systemAction.permissionCheckCount, 1);
    expect(find.text('Fresh'), findsOneWidget);
    await teardownView(tester);

    await pumpAccessView(tester);
    expect(systemAction.loadCount, 2);
    expect(systemAction.permissionCheckCount, 2);

    await teardownView(tester);
  });

  group('installed apps permission', () {
    testWidgets('keeps known apps and choices while offering authorization', (
      tester,
    ) async {
      systemAction.installedAppsPermissionGranted = false;
      const props = AccessControlProps(
        enable: true,
        acceptList: ['com.example.uninstalled'],
        rejectList: ['com.example.browser', 'com.android.settings'],
      );
      seedAccessControl(props);
      await pumpAccessView(tester);

      expect(find.text('Browser'), findsOneWidget);
      expect(find.text('App list permission required'), findsOneWidget);
      await tester.tap(find.widgetWithText(TonalButton, 'Authorize'));
      await tester.pumpAndSettle();

      expect(systemAction.requestCount, 1);
      expect(find.text('Authorize'), findsNothing);
      expect(container.read(accessControlStateProvider), props);
      expect(container.read(vpnSettingProvider).accessControlProps, props);
      await teardownView(tester);
    });

    testWidgets('prompts for the permission when the app list is empty', (
      tester,
    ) async {
      container.read(packagesProvider.notifier).value = [];
      systemAction.installedAppsPermissionGranted = false;
      seedAccessControl(const AccessControlProps(enable: true));

      await pumpAccessView(tester);

      expect(find.text('App list permission required'), findsOneWidget);
      expect(find.widgetWithText(FilledButton, 'Authorize'), findsOneWidget);
      expect(find.text('No data'), findsNothing);
      await openBarMenu(tester);
      expect(find.text('Select all'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('keeps the plain empty status once the permission is held', (
      tester,
    ) async {
      container.read(packagesProvider.notifier).value = [];
      seedAccessControl(const AccessControlProps(enable: true));

      await pumpAccessView(tester);

      expect(find.text('No data'), findsOneWidget);
      expect(find.text('App list permission required'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('reloads the app list once the permission is granted', (
      tester,
    ) async {
      container.read(packagesProvider.notifier).value = [];
      systemAction.installedAppsPermissionGranted = false;
      systemAction.grantedPackages = _packages;
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      await tester.tap(find.widgetWithText(FilledButton, 'Authorize'));
      await tester.pumpAndSettle();

      expect(systemAction.requestCount, 1);
      expect(find.text('App list permission required'), findsNothing);
      expect(find.text('Browser'), findsOneWidget);
      expect(find.text('Chat'), findsOneWidget);

      await teardownView(tester);
    });

    testWidgets('offers system settings when the permission stays denied', (
      tester,
    ) async {
      container.read(packagesProvider.notifier).value = [];
      systemAction.installedAppsPermissionGranted = false;
      systemAction.grantOnRequest = false;
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);

      await tester.tap(find.widgetWithText(FilledButton, 'Authorize'));
      await tester.pumpAndSettle();

      expect(find.widgetWithText(TextButton, 'Settings'), findsOneWidget);

      await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
      await tester.pumpAndSettle();

      await teardownView(tester);
    });
  });

  group('save', () {
    testWidgets('saves application changes without closing search', (
      tester,
    ) async {
      seedAccessControl(const AccessControlProps(enable: true));
      await pumpAccessView(tester);
      await tester.tap(find.byTooltip('Search'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), 'chat');
      await tester.pumpAndSettle();

      for (final expected in [
        ['com.example.chat'],
        <String>[],
      ]) {
        await tester.tap(find.text('Chat'));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Save').hitTestable());
        await tester.pumpAndSettle();

        expect(
          container.read(vpnSettingProvider).accessControlProps.rejectList,
          expected,
        );
        expect(find.byType(TextField).hitTestable(), findsOneWidget);
        expect(find.text('Browser'), findsNothing);
        expect(find.byTooltip('Save').hitTestable(), findsNothing);
      }
      await teardownView(tester);
    });

    testWidgets('offers no save action while nothing has changed', (
      tester,
    ) async {
      seedAccessControl(const AccessControlProps(enable: true));

      await pumpAccessView(tester);
      await openBarMenu(tester);

      expect(find.text('Save'), findsNothing);

      await teardownView(tester);
    });

    testWidgets('keeps hidden packages and sorts what it persists', (
      tester,
    ) async {
      seedAccessControl(
        const AccessControlProps(
          enable: true,
          rejectList: [
            'com.example.uninstalled',
            'com.example.offline',
            'com.android.settings',
          ],
        ),
      );
      await pumpAccessView(tester);

      await tester.tap(find.text('Chat'));
      await tester.pump();
      await tester.tap(find.text('Browser'));
      await tester.pump();

      await tester.tap(find.byTooltip('Save'));
      await tester.pumpAndSettle();

      final saved = container
          .read(vpnSettingProvider)
          .accessControlProps
          .rejectList;
      expect(saved, [
        'com.android.settings',
        'com.example.browser',
        'com.example.chat',
        'com.example.offline',
        'com.example.uninstalled',
      ]);

      await teardownView(tester);
    });

    testWidgets('saving a display filter preserves both lists as saved', (
      tester,
    ) async {
      const props = AccessControlProps(
        enable: true,
        isFilterSystemApp: false,
        acceptList: ['com.example.offline', 'com.example.browser'],
        rejectList: ['com.example.chat', 'com.android.settings'],
      );
      seedAccessControl(props);
      await pumpAccessView(tester);

      await openBarMenu(tester);
      await tester.tap(accessMenuItem(AppLocalizations.current.settings));
      await tester.pumpAndSettle();
      await tester.tap(accessMenuItem(AppLocalizations.current.systemApp));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Save'));
      await tester.pumpAndSettle();

      final saved = container.read(vpnSettingProvider).accessControlProps;
      expect(saved, props.copyWith(isFilterSystemApp: true));
      expect(saved.forRouting, props.forRouting);
      await teardownView(tester);
    });
  });

  group('smart selection', () {
    testWidgets('preserves both lists when the platform scan fails', (
      tester,
    ) async {
      systemAction.scanError = PlatformException(code: 'scan-failed');
      const props = AccessControlProps(
        enable: true,
        acceptList: ['com.example.chat'],
        rejectList: ['com.example.browser', 'com.example.uninstalled'],
      );
      seedAccessControl(props);
      await pumpAccessView(tester);

      await runMenuAction(tester, AppLocalizations.current.intelligentSelected);

      expect(container.read(accessControlStateProvider), props);
      await teardownView(tester);
    });

    testWidgets('only reassigns packages visible through search and filters', (
      tester,
    ) async {
      systemAction.chinaPackages = [
        'com.example.chat',
        'com.android.settings',
        'com.example.offline',
      ];
      seedAccessControl(
        const AccessControlProps(
          enable: true,
          acceptList: ['com.example.chat', 'com.android.settings'],
          rejectList: [
            'com.example.browser',
            'com.example.offline',
            'com.example.uninstalled',
          ],
        ),
      );
      await pumpAccessView(tester);
      container.read(queryProvider(QueryTag.access).notifier).value = 'chat';
      await tester.pump();

      await runMenuAction(tester, AppLocalizations.current.intelligentSelected);

      final state = container.read(accessControlStateProvider);
      expect(state.acceptList, ['com.android.settings']);
      expect(
        state.rejectList,
        unorderedEquals([
          'com.example.browser',
          'com.example.chat',
          'com.example.offline',
          'com.example.uninstalled',
        ]),
      );
      await teardownView(tester);
    });
  });

  group('Android clipboard import', () {
    Future<void> importText(WidgetTester tester, String? text) async {
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        return call.method == 'Clipboard.getData' && text != null
            ? {'text': text}
            : null;
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
      );
      await runMenuAction(tester, AppLocalizations.current.clipboardImport);
    }

    testWidgets('trims and deduplicates valid installed and unknown names', (
      tester,
    ) async {
      await pumpAccessView(tester);
      await importText(
        tester,
        ' com.example.chat \r\nnot a package\ncom.example.chat\n'
        'com.example.A_2\ncom.2invalid\ncom.example.chat.\n',
      );

      expect(container.read(accessControlStateProvider).rejectList, [
        'com.example.chat',
        'com.example.A_2',
      ]);
      await teardownView(tester);
    });

    for (final (label, text) in [
      ('invalid', 'com.1invalid\nno spaces allowed'),
      ('empty', ' \r\n'),
      ('missing', null),
    ]) {
      testWidgets('reports $label clipboard data and keeps the list', (
        tester,
      ) async {
        const props = AccessControlProps(rejectList: ['com.example.chat']);
        seedAccessControl(props);
        await pumpAccessView(tester);

        await importText(tester, text);

        expect(
          find.text('No package names found in the clipboard'),
          findsOneWidget,
        );
        expect(container.read(accessControlStateProvider), props);
        await teardownView(tester);
      });
    }
  });
}
