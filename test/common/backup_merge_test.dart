import 'dart:convert';
import 'dart:io';

import 'package:drift/native.dart';
import 'package:fl_clash/common/cloud_backup.dart';
import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/common/migration.dart';
import 'package:fl_clash/database/database.dart' as db;
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart';

import '../helpers/backup_codec.dart';

void main() {
  useRustBackupCodec();

  group('cloud application rules', () {
    const conflict = 'windows:PROCESS-NAME:shared.exe';
    const localOnly = 'windows:PROCESS-NAME:local.exe';
    const remoteOnly = 'windows:PROCESS-NAME:remote.exe';
    const local = Config(
      themeProps: ThemeProps(),
      vpnProps: VpnProps(
        accessControlProps: AccessControlProps(
          enable: true,
          acceptList: [conflict],
          desktopRules: {conflict: true, localOnly: false},
        ),
      ),
      profileRouting: ProfileRouting(
        enabledProfileIds: [1],
        applicationRoutes: {
          conflict: [ApplicationProxyTarget(profileId: 1, group: 'Local')],
          localOnly: [ApplicationProxyTarget(profileId: 1, group: 'Auto')],
        },
        automaticApplicationRoutes: {localOnly},
      ),
    );
    const remote = {
      'applicationRulesByPlatform': {
        'windows': {
          'access': {
            'rejectList': ['windows:PROCESS-NAME:SHARED.EXE', remoteOnly],
            'desktopRules': {
              'windows:PROCESS-NAME:SHARED.EXE': false,
              remoteOnly: true,
            },
          },
          'routing': {
            'applicationRoutes': {
              'windows:PROCESS-NAME:SHARED.EXE': [
                {'profileId': 2, 'group': 'Remote'},
              ],
              remoteOnly: [
                {'profileId': 2, 'group': 'Auto'},
              ],
            },
            'automaticApplicationRoutes': [
              'windows:PROCESS-NAME:SHARED.EXE',
              remoteOnly,
            ],
          },
        },
      },
    };

    test('merge keeps disjoint entries and local rules for the same app', () {
      final merged = cloudApplicationRules(local, remote, platform: 'windows');

      expect(merged.access.enable, isTrue);
      expect(merged.access.acceptList, [conflict]);
      expect(merged.access.rejectList, [remoteOnly]);
      expect(merged.access.desktopRules, {
        conflict: true,
        localOnly: false,
        remoteOnly: true,
      });
      expect(merged.routing.enabledProfileIds, [1]);
      expect(merged.routing.applicationRoutes[conflict]!.single.group, 'Local');
      expect(merged.routing.applicationRoutes[remoteOnly]!.single.profileId, 2);
      expect(merged.routing.automaticApplicationRoutes, {
        localOnly,
        remoteOnly,
      });
    });

    test('local only retains access rules and routes', () {
      final rules = cloudApplicationRules(
        local.copyWith.appSettingProps(
          applicationRuleSyncMode: ApplicationRuleSyncMode.localOnly,
        ),
        remote,
        platform: 'windows',
      );

      expect(rules.access, local.vpnProps.accessControlProps);
      expect(rules.routing, local.profileRouting);
    });

    test(
      'remote only requires same platform and respects an empty snapshot',
      () {
        final preferRemote = local.copyWith.appSettingProps(
          applicationRuleSyncMode: ApplicationRuleSyncMode.remoteOnly,
        );
        const emptyWindows = {
          'applicationRulesByPlatform': {
            'windows': {
              'access': {'enable': true, 'desktopRules': <String, bool>{}},
              'routing': {'applicationRoutes': <String, Object?>{}},
            },
          },
        };
        final foreign = cloudApplicationRules(
          preferRemote,
          emptyWindows,
          platform: 'macos',
        );
        final empty = cloudApplicationRules(
          preferRemote,
          emptyWindows,
          platform: 'windows',
        );

        expect(foreign.access, local.vpnProps.accessControlProps);
        expect(foreign.routing, local.profileRouting);
        expect(empty.access.enable, isTrue);
        expect(empty.access.hasPackages, isFalse);
        expect(empty.access.desktopRules, isEmpty);
        expect(empty.routing.enabledProfileIds, [1]);
        expect(empty.routing.applicationRoutes, isEmpty);
        expect(empty.routing.automaticApplicationRoutes, isEmpty);
      },
    );

    test('malformed access and routing are checked independently', () {
      final preferRemote = local.copyWith.appSettingProps(
        applicationRuleSyncMode: ApplicationRuleSyncMode.remoteOnly,
      );
      final badAccess = cloudApplicationRules(preferRemote, const {
        'applicationRulesByPlatform': {
          'windows': {
            'access': {
              'desktopRules': {'macos:PROCESS-NAME:mail': true},
            },
            'routing': {'applicationRoutes': <String, Object?>{}},
          },
        },
      }, platform: 'windows');
      final badRouting = cloudApplicationRules(preferRemote, const {
        'applicationRulesByPlatform': {
          'windows': {
            'access': {'desktopRules': <String, bool>{}},
            'routing': {'applicationRoutes': 'unreadable'},
          },
        },
      }, platform: 'windows');

      expect(badAccess.access, local.vpnProps.accessControlProps);
      expect(badAccess.routing.applicationRoutes, isEmpty);
      expect(badRouting.access.desktopRules, isEmpty);
      expect(badRouting.routing, local.profileRouting);
    });

    test(
      'Android access is not restored on HarmonyOS with the same package',
      () {
        final preferRemote = local.copyWith.appSettingProps(
          applicationRuleSyncMode: ApplicationRuleSyncMode.remoteOnly,
        );
        final rules = cloudApplicationRules(preferRemote, const {
          'applicationAccessPlatform': 'android',
          'vpnProps': {
            'accessControlProps': {
              'acceptList': ['com.example.browser'],
            },
          },
        }, platform: 'ohos');

        expect(rules.access, local.vpnProps.accessControlProps);
        expect(rules.routing, local.profileRouting);
      },
    );
  });

  test(
    'merge preserves both sets of IDs; local conflicts and settings win',
    () async {
      final root = await Directory.systemTemp.createTemp('backup-merge-');
      addTearDown(() => root.delete(recursive: true));

      Future<String> backup(String name, Map<int, String> profiles) async {
        final directory = await Directory(join(root.path, name)).create();
        final source = db.Database(NativeDatabase.memory());
        final snapshot = join(directory.path, backupDatabaseName);
        try {
          await source.profilesDao.putAll([
            for (final entry in profiles.entries)
              Profile(
                id: entry.key,
                label: entry.value,
                autoUpdateDuration: Duration.zero,
              ).toCompanion(),
          ]);
          await source.customStatement('VACUUM INTO ?', [snapshot]);
        } finally {
          await source.close();
        }
        for (final entry in profiles.entries) {
          final file = File(
            BackupEntries.resolve(
              directory.path,
              BackupEntries.profile(entry.key),
            ),
          );
          await file.parent.create(recursive: true);
          await file.writeAsString(entry.value);
        }
        final path = join(directory.path, 'backup.tar.xz');
        await writeBackupArchive(
          archivePath: path,
          configMap: {
            'version': Migration.currentVersion,
            'source': name,
            if (name == 'local')
              'applicationRulesByPlatform': {
                'windows': {
                  'access': {
                    'desktopRules': {'windows:PROCESS-NAME:a.exe': true},
                  },
                },
              }
            else ...{
              'applicationAccessPlatform': 'macos',
              'vpnProps': {
                'accessControlProps': {
                  'acceptList': ['macos:PROCESS-NAME:b'],
                },
              },
              'profileRouting': {
                'enabledProfileIds': [3],
                'applicationRoutes': <String, Object?>{},
              },
            },
          },
          databaseSnapshotPath: snapshot,
          homeDirPath: directory.path,
          entries: profiles.keys.map(BackupEntries.profile),
        );
        return path;
      }

      final local = await backup('local', {
        1: 'Local conflict',
        2: 'Local only',
      });
      final remote = await backup('remote', {
        1: 'Remote conflict',
        3: 'Remote only',
      });
      final original = await File(local).readAsBytes();
      final output = join(root.path, 'merged.tar.xz');
      await mergeBackupArchives((
        localPath: local,
        remotePath: remote,
        outputPath: output,
        workDir: root.path,
      ));
      final staging = join(root.path, 'verify');
      final restored = await readBackupArchive(
        archivePath: output,
        stagingDirPath: staging,
      );
      expect(
        {for (final p in restored.profiles) p.id: p.label},
        {1: 'Local conflict', 2: 'Local only', 3: 'Remote only'},
      );
      expect(restored.configMap?['source'], 'local');
      expect(restored.configMap?['applicationRulesByPlatform'], {
        'windows': {
          'access': {
            'desktopRules': {'windows:PROCESS-NAME:a.exe': true},
          },
        },
        'macos': {
          'access': {
            'acceptList': ['macos:PROCESS-NAME:b'],
          },
          'routing': {
            'applicationRoutes': <String, Object?>{},
            'automaticApplicationRoutes': null,
          },
        },
      });
      for (final profile in restored.profiles) {
        expect(
          await File(
            BackupEntries.resolve(staging, BackupEntries.profile(profile.id)),
          ).readAsString(),
          profile.label,
        );
      }
      expect(await File(local).readAsBytes(), original);
      expect(jsonEncode(restored.configMap), isNot(contains('password')));
    },
  );
}
