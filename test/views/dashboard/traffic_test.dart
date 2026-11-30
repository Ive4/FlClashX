import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/views/dashboard/layout.dart';
import 'package:fl_clash/views/dashboard/widgets/traffic.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../../helpers/test_app.dart';
import '../../helpers/test_profiles.dart';

void main() {
  Future<ProviderContainer> pumpTraffic(
    WidgetTester tester, {
    required DashboardDensity density,
    required List<int> enabled,
    double textScale = 1,
    List<Group>? groups,
  }) async {
    final container = ProviderContainer(
      overrides: [
        profilesProvider.overrideWith(
          () => TestProfiles([
            for (var id = 1; id <= 6; id++)
              Profile(id: id, label: 'P$id', autoUpdateDuration: Duration.zero),
          ]),
        ),
      ],
    );
    addTearDown(container.dispose);
    addTearDown(container.listen(groupsProvider, (_, _) {}).close);
    container.read(profileRoutingProvider.notifier).setEnabledProfiles(enabled);
    container.read(runTimeProvider.notifier).value = 1;
    container.read(groupsProvider.notifier).value =
        groups ??
        [
          for (var id = 1; id <= 6; id++)
            Group(name: 'flclash-$id-Auto $id', type: GroupType.Selector),
        ];
    container.read(totalTrafficProvider.notifier).value = const Traffic(
      up: 1 << 30,
      down: 1 << 30,
    );
    await tester.pumpWidget(
      UncontrolledProviderScope(
        container: container,
        child: TestApp(
          locale: const Locale('en'),
          child: Scaffold(
            body: MediaQuery(
              data: MediaQueryData(textScaler: TextScaler.linear(textScale)),
              child: DashboardDensityScope(
                density: density,
                scale: textScale,
                child: SizedBox(
                  width: density.isDesktop ? 468 : 320,
                  height: density.isDesktop ? 176 * textScale : null,
                  child: const NetworkSpeedCard(),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    return container;
  }

  Finder onCard(int id, String text) => find.descendant(
    of: find.byKey(ValueKey(id)),
    matching: find.text(text, findRichText: true),
  );

  testWidgets('the first group stays visible above the pager at large scale', (
    tester,
  ) async {
    await pumpTraffic(
      tester,
      density: DashboardDensity.compact,
      enabled: [1, 2, 3, 4, 5],
      textScale: 1.35,
      groups: const [
        Group(name: 'flclash-1-应用策略组', type: GroupType.Selector),
        Group(name: 'flclash-1-自动选择', type: GroupType.Selector),
      ],
    );

    final group = onCard(1, '应用策略组');
    expect(group.hitTestable(), findsOneWidget);
    expect(find.byTooltip('应用策略组 · 自动选择'), findsOneWidget);
    expect(
      tester.getBottomLeft(group).dy,
      lessThan(tester.getBottomLeft(find.byKey(const ValueKey(1))).dy),
    );
    expect(tester.takeException(), isNull);
  });

  TrackerInfo connection(
    String id,
    List<String> chains, {
    int upload = 0,
    int download = 0,
  }) => TrackerInfo(
    id: id,
    metadata: const Metadata(),
    start: DateTime.utc(2026),
    chains: chains,
    rule: 'MATCH',
    rulePayload: '',
    upload: upload,
    download: download,
  );

  for (final density in [DashboardDensity.compact, DashboardDensity.mobile]) {
    testWidgets(
      'all three profiles show only proxy traffic in ${density.name}',
      (tester) async {
        final container = await pumpTraffic(
          tester,
          density: density,
          enabled: [1, 2, 3],
        );
        final requests = container.read(requestsProvider.notifier);
        requests.addRequest(
          connection('p1', ['flclash-1-JP', 'flclash-1-Auto 1']),
        );
        requests.updateTraffic({'p1': (upload: 1024, download: 0)});
        requests.sync(
          [
            connection('p1', [
              'flclash-1-JP',
              'flclash-1-Auto 1',
            ], upload: 1024),
            connection('p2', [
              'Provider HK',
              'flclash-2-Auto 2',
            ], download: 2048),
            connection('direct', [
              'DIRECT',
              'flclash-3-Auto 3',
            ], download: 1 << 20),
            connection('compatible', [
              'COMPATIBLE',
              'flclash-3-Auto 3',
            ], download: 1 << 20),
            connection('blocked', [
              'REJECT',
              'flclash-3-Auto 3',
            ], download: 1 << 20),
            connection('unknown', ['No attribution'], download: 1 << 20),
          ],
          DateTime.utc(2026),
          container.read(requestsProvider).lineage,
        );
        await tester.pump(const Duration(seconds: 1));

        expect(onCard(1, '1 KB/s'), findsOneWidget);
        expect(onCard(2, '2 KB/s'), findsOneWidget);
        expect(onCard(1, 'Total 1 KB'), findsOneWidget);
        expect(onCard(2, 'Total 2 KB'), findsOneWidget);
        expect(onCard(3, 'Total 0 B'), findsOneWidget);
        for (var id = 1; id <= 3; id++) {
          expect(onCard(id, 'P$id'), findsOneWidget);
          expect(
            tester.getTopLeft(onCard(id, 'Auto $id')).dy,
            greaterThan(tester.getTopLeft(onCard(id, 'P$id')).dy),
          );
        }
        expect(find.text('P4', findRichText: true), findsNothing);
        expect(find.byType(PageView), findsNothing);
        expect(tester.takeException(), isNull);

        await tester.pump(const Duration(seconds: 1));
        expect(onCard(1, '1 KB/s'), findsNothing);
        expect(onCard(1, 'Total 1 KB'), findsOneWidget);
      },
    );

    testWidgets('five profiles can be paged in ${density.name}', (
      tester,
    ) async {
      await pumpTraffic(tester, density: density, enabled: [1, 2, 3, 4, 5]);

      for (var id = 1; id <= 4; id++) {
        expect(onCard(id, 'P$id').hitTestable(), findsOneWidget);
      }
      expect(onCard(5, 'P5').hitTestable(), findsNothing);
      await tester.drag(find.byType(PageView), const Offset(-420, 0));
      await tester.pumpAndSettle();
      expect(onCard(5, 'P5').hitTestable(), findsOneWidget);
      expect(onCard(5, 'Auto 5'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  }

  testWidgets('an unscoped connection keeps its original profile', (
    tester,
  ) async {
    final container = await pumpTraffic(
      tester,
      density: DashboardDensity.mobile,
      enabled: [1],
    );
    final requests = container.read(requestsProvider.notifier);
    requests.addRequest(connection('old', ['JP', 'Auto']));
    container.read(profileRoutingProvider.notifier).setEnabledProfiles([2]);
    requests.updateTraffic({'old': (upload: 1024, download: 0)});
    requests.addRequest(connection('new', ['HK', 'Media'], upload: 2048));
    await tester.pump(const Duration(seconds: 1));
    expect(onCard(2, 'Total 2 KB'), findsOneWidget);

    container.read(profileRoutingProvider.notifier).setEnabledProfiles([1, 2]);
    await tester.pump();
    expect(onCard(1, 'Total 1 KB'), findsOneWidget);
    expect(onCard(2, 'Total 2 KB'), findsOneWidget);
  });
}
