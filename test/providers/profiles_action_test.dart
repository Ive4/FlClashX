import 'dart:async';
import 'dart:io';

import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/core/controller.dart';
import 'package:fl_clash/core/interface.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/l10n/l10n.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/action.dart';
import 'package:fl_clash/providers/app.dart';
import 'package:fl_clash/providers/config.dart';
import 'package:fl_clash/providers/core.dart';
import 'package:fl_clash/providers/database.dart';
import 'package:fl_clash/state.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mocktail/mocktail.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:yaml/yaml.dart';

import '../helpers/app_paths.dart';
import '../helpers/test_app.dart';
import '../helpers/test_profiles.dart';

class _MockCoreHandlerInterface extends Mock implements CoreHandlerInterface {}

class _SubscriptionHttpOverrides extends HttpOverrides {}

class _RecordingProfileUpdates extends ProfilesAction {
  final updated = <int>[];
  final failures = <int, Exception>{};

  @override
  Future<void> updateProfile(
    Profile profile, {
    bool showLoading = false,
  }) async {
    updated.add(profile.id);
    final failure = failures[profile.id];
    if (failure != null) throw failure;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory home;
  late _MockCoreHandlerInterface core;
  late ProviderContainer container;

  setUpAll(() async {
    await AppLocalizations.load(const Locale('en'));
    home = Directory.systemTemp.createTempSync('flclash-profiles-action-');
    await useAppPaths(home);
  });

  tearDownAll(() {
    if (home.existsSync()) home.deleteSync(recursive: true);
  });

  setUp(() {
    core = _MockCoreHandlerInterface();
    when(() => core.validateConfig(any())).thenAnswer((_) async => '');
    container = ProviderContainer(
      overrides: [
        profilesProvider.overrideWith(TestProfiles.new),
        coreHandlerProvider.overrideWithValue(CoreController.scoped(core)),
      ],
    );
    addTearDown(container.dispose);
    globalState.container = container;
  });

  void decodesTo(String link, List<Map<String, dynamic>> proxies) {
    when(
      () => core.decodeShareLinks([link]),
    ).thenAnswer((_) async => [proxies]);
  }

  Future<void> pumpHost(WidgetTester tester) async {
    const size = Size(1200, 1000);
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    container.read(viewSizeProvider.notifier).value = size;
    await tester.pumpWidget(
      UncontrolledProviderScope(
        container: container,
        child: const TestApp(withStatusManager: true, child: SizedBox()),
      ),
    );
  }

  Future<List<Map>> savedProxies(Profile profile) async {
    final config = loadYaml(await (await profile.file).readAsString()) as Map;
    return [for (final proxy in config['proxies'] as List) proxy as Map];
  }

  test('a local proxy import saves one group and a default route', () async {
    await container
        .read(profilesActionProvider.notifier)
        .addLocalProxyProfile(
          name: 'FatCat',
          address: 'http://127.0.0.1:7899',
          username: 'user',
          password: 'pass',
        );

    final profile = container.read(profilesProvider).single;
    final config = loadYaml(await (await profile.file).readAsString()) as Map;
    expect(profile.label, 'FatCat');
    final node = (config['proxies'] as List).single as Map;
    expect(node['type'], 'http');
    expect(node['server'], '127.0.0.1');
    expect(node['port'], 7899);
    expect(node['username'], 'user');
    expect(node['password'], 'pass');
    final group = (config['proxy-groups'] as List).single as Map;
    expect(group['name'], 'FatCat');
    expect(group['proxies'], [node['name']]);
    expect(config['rules'], ['MATCH,FatCat']);
  });

  test('an invalid local proxy endpoint creates no profile', () async {
    await expectLater(
      container
          .read(profilesActionProvider.notifier)
          .addLocalProxyProfile(
            name: 'FatCat',
            address: 'http://127.0.0.1:7899/path',
          ),
      throwsA(isA<MessageException>()),
    );
    expect(container.read(profilesProvider), isEmpty);
    verifyNever(() => core.validateConfig(any()));
  });

  group('post-start subscription updates', () {
    Profile remote(String label) =>
        Profile.normal(
          label: label,
          url: 'https://example.invalid/$label',
        ).copyWith(
          autoUpdate: false,
          lastUpdateDate: DateTime.now().add(const Duration(days: 1)),
        );

    _RecordingProfileUpdates updatesFor(
      List<Profile> profiles,
      int? currentId, {
      List<int>? enabledIds,
    }) {
      final action = _RecordingProfileUpdates();
      container = ProviderContainer(
        overrides: [
          profilesProvider.overrideWith(() => TestProfiles(profiles)),
          currentProfileIdProvider.overrideWithBuild((_, _) => currentId),
          if (enabledIds != null)
            profileRoutingProvider.overrideWithBuild(
              (_, _) => ProfileRouting(enabledProfileIds: enabledIds),
            ),
          profilesActionProvider.overrideWith(() => action),
        ],
      );
      globalState.container = container;
      container.read(profilesActionProvider.notifier);
      addTearDown(container.dispose);
      return action;
    }

    test(
      'recovers only the missing current URL profile after startup',
      () async {
        final current = remote('current');
        final other = remote('other');
        final action = updatesFor([current, other], current.id);

        await action.autoUpdateProfiles(recoverMissingEnabled: true);

        expect(action.updated, [current.id]);
        expect(
          await File(await appPath.getProfilePath('${current.id}')).exists(),
          isFalse,
        );
      },
    );

    test('recovers every enabled subscription with a missing cache', () async {
      final first = remote('first');
      final second = remote('second');
      final disabled = remote('disabled');
      final action = updatesFor(
        [first, second, disabled],
        disabled.id,
        enabledIds: [first.id, second.id],
      );

      await action.autoUpdateProfiles(recoverMissingEnabled: true);

      expect(action.updated, [first.id, second.id]);
    });

    test('a cached current profile still respects disabled updates', () async {
      final profile = remote('cached');
      final cached = File(await appPath.getProfilePath('${profile.id}'));
      await cached.parent.create(recursive: true);
      await cached.writeAsString('proxies: []');
      final action = updatesFor([profile], profile.id);

      await action.autoUpdateProfiles(recoverMissingEnabled: true);

      expect(action.updated, isEmpty);
      expect(await cached.readAsString(), 'proxies: []');
    });

    test(
      'a failed download keeps the cached subscription and running state',
      () async {
        globalState.packageInfo = PackageInfo(
          appName: 'FlClash',
          packageName: 'com.follow.clash',
          version: '0.0.0',
          buildNumber: '0',
        );
        final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
        addTearDown(() => server.close(force: true));
        var downloads = 0;
        server.listen((request) async {
          downloads++;
          request.response.statusCode = HttpStatus.serviceUnavailable;
          await request.response.close();
        });
        final profile = remote('unavailable').copyWith(
          url: 'http://127.0.0.1:${server.port}/subscription',
          autoUpdate: true,
          lastUpdateDate: null,
        );
        final cached = File(await appPath.getProfilePath('${profile.id}'));
        await cached.parent.create(recursive: true);
        await cached.writeAsString('proxies: [cached]');
        container.read(profilesProvider.notifier).put(profile);
        container.read(currentProfileIdProvider.notifier).value = profile.id;
        container.read(initProvider.notifier).value = true;
        container.read(coreStatusProvider.notifier).value =
            CoreStatus.connected;

        await HttpOverrides.runWithHttpOverrides(
          () => container
              .read(profilesActionProvider.notifier)
              .autoUpdateProfiles(),
          _SubscriptionHttpOverrides(),
        );

        expect(downloads, 1);
        expect(await cached.readAsString(), 'proxies: [cached]');
        expect(container.read(profilesProvider), [profile]);
        expect(container.read(initProvider), isTrue);
        expect(container.read(coreStatusProvider), CoreStatus.connected);
        verifyNever(() => core.validateConfig(any()));
      },
    );

    test('periodic checks do not force missing-file recovery', () async {
      final profile = remote('periodic');
      final action = updatesFor([profile], profile.id);

      await action.autoUpdateProfiles();

      expect(action.updated, isEmpty);
    });

    for (final failure in [
      Exception('update failed'),
      TimeoutException('subscription timed out'),
    ]) {
      test(
        'an update $failure preserves the cache and continues the batch',
        () async {
          final first = remote(
            'first',
          ).copyWith(autoUpdate: true, lastUpdateDate: null);
          final second = remote(
            'second',
          ).copyWith(autoUpdate: true, lastUpdateDate: null);
          final cached = File(await appPath.getProfilePath('${first.id}'));
          await cached.parent.create(recursive: true);
          await cached.writeAsString('proxies: [cached]');
          final action = updatesFor([first, second], first.id)
            ..failures[first.id] = failure;
          container.read(initProvider.notifier).value = true;
          container.read(coreStatusProvider.notifier).value =
              CoreStatus.connected;

          await action.autoUpdateProfiles(recoverMissingEnabled: true);

          expect(action.updated, [first.id, second.id]);
          expect(await cached.readAsString(), 'proxies: [cached]');
          expect(container.read(profilesProvider), [first, second]);
          expect(container.read(initProvider), isTrue);
          expect(container.read(coreStatusProvider), CoreStatus.connected);
        },
      );
    }
  });

  group('addProfileFromLink with a share link', () {
    test('saves a file profile named after the proxy it holds', () async {
      const link = 'vless://id@hk.example.com:443#HK';
      decodesTo(link, [
        {'name': 'HK', 'type': 'vless', 'server': 'hk.example.com'},
      ]);

      await container
          .read(profilesActionProvider.notifier)
          .addProfileFromLink(link);

      final profile = container.read(profilesProvider).single;
      expect(profile.type, ProfileType.file);
      expect(profile.url, isEmpty);
      expect(profile.label, 'HK');
      expect(await savedProxies(profile), [
        {'name': 'HK', 'type': 'vless', 'server': 'hk.example.com'},
      ]);
      verify(() => core.validateConfig(any())).called(1);
    });

    test('names an unnamed proxy after its server', () async {
      const link = 'ss://YWVzLTEyOC1nY206cGFzcw@ss.example.com:8388';
      decodesTo(link, [
        {'name': '', 'type': 'ss', 'server': 'ss.example.com'},
      ]);

      await container
          .read(profilesActionProvider.notifier)
          .addProfileFromLink(link, label: 'Mine');

      final profile = container.read(profilesProvider).single;
      expect(profile.label, 'Mine');
      expect((await savedProxies(profile)).single['name'], 'ss.example.com');
    });

    test('moves a proxy off a name mihomo reserves', () async {
      const link = 'trojan://pass@t.example.com:443#DIRECT';
      decodesTo(link, [
        {'name': 'DIRECT', 'type': 'trojan', 'server': 't.example.com'},
      ]);

      await container
          .read(profilesActionProvider.notifier)
          .addProfileFromLink(link);

      final profile = container.read(profilesProvider).single;
      expect((await savedProxies(profile)).single['name'], 'DIRECT-01');
    });

    testWidgets('reports a link no proxy can be read from and adds nothing', (
      tester,
    ) async {
      const link = 'vmess://not-base64';
      decodesTo(link, const []);
      await pumpHost(tester);

      await container
          .read(profilesActionProvider.notifier)
          .addProfileFromLink(link);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();

      expect(find.text(currentAppLocalizations.shareLinksInvalid), findsOne);
      expect(container.read(profilesProvider), isEmpty);
      verifyNever(() => core.validateConfig(any()));
    });
  });

  group('addProfilesFromLinks with share links', () {
    const links = [
      'vless://id@hk.example.com:443#HK',
      'trojan://pass@hk2.example.com:443#HK',
      'ss://YWVzLTEyOC1nY206cGFzcw@ss.example.com:8388',
    ];

    test('makes one profile of all their proxies', () async {
      when(() => core.decodeShareLinks(links)).thenAnswer(
        (_) async => [
          [
            {'name': 'HK', 'type': 'vless', 'server': 'hk.example.com'},
          ],
          [
            {'name': 'HK', 'type': 'trojan', 'server': 'hk2.example.com'},
          ],
          [
            {'name': '', 'type': 'ss', 'server': 'ss.example.com'},
          ],
        ],
      );

      await container
          .read(profilesActionProvider.notifier)
          .addProfilesFromLinks(links);

      final profile = container.read(profilesProvider).single;
      expect(profile.type, ProfileType.file);
      expect(
        profile.label,
        currentAppLocalizations.proxiesProfileLabel('HK', 3),
      );
      expect(
        [for (final proxy in await savedProxies(profile)) proxy['name']],
        ['HK', 'HK-01', 'ss.example.com'],
      );
      verify(() => core.decodeShareLinks(links)).called(1);
    });

    testWidgets('names the link no proxy can be read from and adds nothing', (
      tester,
    ) async {
      when(() => core.decodeShareLinks(links)).thenAnswer(
        (_) async => [
          [
            {'name': 'HK', 'type': 'vless', 'server': 'hk.example.com'},
          ],
          const [],
          [
            {'name': '', 'type': 'ss', 'server': 'ss.example.com'},
          ],
        ],
      );
      await pumpHost(tester);

      await container
          .read(profilesActionProvider.notifier)
          .addProfilesFromLinks(links);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();

      final l10n = currentAppLocalizations;
      expect(
        find.text(
          l10n.failedItem(links.first, l10n.shareLinkUnreadable(links[1])),
        ),
        findsOne,
      );
      expect(container.read(profilesProvider), isEmpty);
      verifyNever(() => core.validateConfig(any()));
    });
  });
}
