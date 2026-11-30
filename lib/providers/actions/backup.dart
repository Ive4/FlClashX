part of '../action.dart';

typedef BackupDelivery = Future<bool> Function(String archivePath);

/// Returns the archive to restore, or null when the user backed out. A source
/// that downloads writes to [downloadPath], which is removed afterwards.
typedef BackupFetch = Future<String?> Function(String downloadPath);

@Riverpod(keepAlive: true)
class BackupAction extends _$BackupAction {
  @override
  void build() {}

  Future<bool> backup(
    BackupDelivery deliver, {
    BackupFetch? mergeFrom,
    bool cloudSync = false,
    BackupFetch? existingCloudBackup,
  }) {
    return _withWorkDir((workDir) async {
      Map<String, Object?>? remoteConfig;
      if (cloudSync && mergeFrom == null && existingCloudBackup != null) {
        final remotePath = await existingCloudBackup(
          join(workDir, 'remote.backup'),
        );
        if (remotePath != null) {
          remoteConfig = await readBackupConfigTask((
            archivePath: remotePath,
            stagingDirPath: join(workDir, 'remote-config'),
          ));
        }
      }
      var archivePath = await _createArchive(
        workDir,
        cloudSync: cloudSync,
        remoteConfig: remoteConfig,
      );
      if (mergeFrom != null) {
        final remotePath = await mergeFrom(join(workDir, 'remote.backup'));
        if (remotePath == null) return false;
        final mergedPath = join(workDir, 'merged.tar.xz');
        await mergeBackupTask((
          localPath: archivePath,
          remotePath: remotePath,
          outputPath: mergedPath,
          workDir: workDir,
        ));
        archivePath = mergedPath;
      }
      return deliver(archivePath);
    });
  }

  Future<bool> restore(
    RestoreOption option,
    BackupFetch fetch, {
    RestoreStrategy? strategy,
    bool cloudSync = false,
  }) {
    return _withWorkDir((workDir) async {
      final archivePath = await fetch(join(workDir, 'download.tar.xz'));
      if (archivePath == null) {
        return false;
      }
      final stagingDirPath = join(workDir, 'staging');
      final MigrationData data;
      try {
        data = await restoreTask((
          archivePath: archivePath,
          stagingDirPath: stagingDirPath,
        ));
      } on BackupException catch (e) {
        throw MessageException(switch (e.failure) {
          BackupFailure.invalid => currentAppLocalizations.invalidBackupFile,
          BackupFailure.newerVersion =>
            currentAppLocalizations.backupFromNewerVersion,
        });
      }
      await applyRestore(
        data,
        option,
        stagingDirPath: stagingDirPath,
        strategy: strategy,
        cloudSync: cloudSync,
      );
      return true;
    });
  }

  Future<bool> _withWorkDir(Future<bool> Function(String workDir) run) async {
    final workDir = Directory(join(await appPath.tempPath, 'backup$uniqueId'));
    await workDir.create(recursive: true);
    try {
      return await run(workDir.path);
    } finally {
      await workDir.safeDelete(recursive: true);
      await _discardLegacyStaging();
    }
  }

  /// Earlier versions staged restores in the home directory and never removed
  /// the downloaded archive.
  Future<void> _discardLegacyStaging() async {
    final homeDirPath = await appPath.homeDirPath;
    await File(join(homeDirPath, 'backup.zip')).safeDelete();
    await Directory(join(homeDirPath, 'restore')).safeDelete(recursive: true);
  }

  Future<String> _createArchive(
    String workDir, {
    required bool cloudSync,
    Map<String, Object?>? remoteConfig,
  }) async {
    final databaseSnapshotPath = join(workDir, backupDatabaseName);
    await database.customStatement('VACUUM INTO ?', [databaseSnapshotPath]);
    final (profileIds, scriptIds, providers) = await (
      database.profilesDao.query().map((item) => item.id).get(),
      database.scriptsDao.query().map((item) => item.id).get(),
      database.clashProvidersDao.query().get(),
    ).wait;
    final config = ref.read(configProvider);
    final platform = Platform.operatingSystem;
    final configMap = cloudSync
        ? retainCloudApplicationScopes(
            cloudBackupConfig(config, platform),
            remoteConfig,
          )
        : (config.toJson()..['applicationAccessPlatform'] = platform);
    configMap['version'] = await preferences.getVersion();
    final archivePath = join(workDir, 'backup.tar.xz');
    await backupTask((
      archivePath: archivePath,
      configMap: configMap,
      databaseSnapshotPath: databaseSnapshotPath,
      homeDirPath: await appPath.homeDirPath,
      entries: BackupEntries.of(
        profileIds: profileIds,
        scriptIds: scriptIds,
        providers: providers,
      ),
    ));
    return archivePath;
  }

  @visibleForTesting
  Future<void> applyRestore(
    MigrationData data,
    RestoreOption option, {
    String? stagingDirPath,
    RestoreStrategy? strategy,
    bool cloudSync = false,
  }) async {
    final configMap = data.configMap;
    final config = switch (option) {
      RestoreOption.all when configMap != null => Config.fromJson(
        cloudSync ? cloudPortableSettings(configMap) : configMap,
      ),
      _ => null,
    };
    final isOverride =
        (strategy ?? ref.read(appSettingProvider).restoreStrategy) ==
        RestoreStrategy.override;
    final previousProviders = await database.clashProvidersDao.query().get();
    final putBack = stagingDirPath == null
        ? null
        : await _copyStagedFiles(data, stagingDirPath);
    try {
      await database.restore(
        data.profiles,
        data.scripts,
        data.rules,
        data.disabledRules,
        data.proxyGroups,
        clashProviders: data.clashProviders,
        customProxies: data.customProxies,
        proxyDialers: data.proxyDialers,
        isOverride: isOverride,
      );
    } catch (_) {
      await putBack?.call();
      rethrow;
    }
    if (cloudSync) await _applyCloudSettings(config, configMap);
    await _clearReplacedProviderCaches(previousProviders);
    await _clearOutdatedCompiledRuleSets(data.clashProviders);
    if (cloudSync || config == null) {
      return;
    }
    final savedAccess = config.vpnProps.accessControlProps;
    final savedApps = [
      ...savedAccess.acceptList,
      ...savedAccess.rejectList,
      ...?savedAccess.desktopRules?.keys,
    ];
    final desktop = system.isWindows || system.isMacOS;
    final compatibleApps = desktop
        ? savedApps.any(
            (value) =>
                ApplicationIdentity.fromSelection(
                  value,
                  windows: system.isWindows,
                ) !=
                null,
          )
        : !savedApps.any(
            (value) =>
                value.startsWith('windows:') || value.startsWith('macos:'),
          );
    final sameDesktop =
        desktop &&
        configMap?['applicationAccessPlatform'] == Platform.operatingSystem;
    final accessControlProps =
        sameDesktop || (savedAccess.hasPackages && compatibleApps)
        ? config.vpnProps.accessControlProps
        : ref.read(vpnSettingProvider).accessControlProps;
    writeConfig(
      ref,
      config.copyWith(
        davProps: config.davProps ?? ref.read(davSettingProvider),
        vpnProps: config.vpnProps.copyWith(
          accessControlProps: accessControlProps,
        ),
      ),
    );
  }

  Future<void> _applyCloudSettings(
    Config? remoteSettings,
    Map<String, Object?>? remoteConfig,
  ) async {
    final profileIds = (await database.profilesDao.ids().get()).toSet();
    final local = ref.read(configProvider);
    final enabled = ref
        .read(enabledProfileIdsProvider)
        .where(profileIds.contains)
        .toList();
    final current = enabled.contains(local.currentProfileId)
        ? local.currentProfileId
        : enabled.firstOrNull;
    final rules = cloudApplicationRules(
      local,
      remoteConfig,
      platform: Platform.operatingSystem,
    );
    final routing = rules.routing.copyWith(enabledProfileIds: enabled);
    final vpn = (remoteSettings ?? local).vpnProps.copyWith(
      accessControlProps: rules.access,
    );
    if (remoteSettings == null) {
      ref.read(profileRoutingProvider.notifier).value = routing;
      ref.read(currentProfileIdProvider.notifier).value = current;
      ref.read(vpnSettingProvider.notifier).value = vpn;
      return;
    }
    writeConfig(
      ref,
      remoteSettings.copyWith(
        currentProfileId: current,
        profileRouting: routing,
        appSettingProps: remoteSettings.appSettingProps.copyWith(
          applicationRuleSyncMode:
              local.appSettingProps.applicationRuleSyncMode,
        ),
        davProps: remoteSettings.davProps ?? local.davProps,
        vpnProps: vpn,
      ),
    );
  }

  /// The files go in before the rows that name them, so the returned callback
  /// is how a restore whose rows fail takes them back out.
  Future<Future<void> Function()> _copyStagedFiles(
    MigrationData data,
    String stagingDirPath,
  ) async {
    final homeDirPath = await appPath.homeDirPath;
    final replacedDirPath = join(stagingDirPath, 'replaced');
    final copied = <String, bool>{};
    Future<void> putBack() async {
      for (final MapEntry(key: entry, value: replaced) in copied.entries) {
        final target = BackupEntries.resolve(homeDirPath, entry);
        if (replaced) {
          await File(
            BackupEntries.resolve(replacedDirPath, entry),
          ).safeCopy(target);
        } else {
          await File(target).safeDelete();
        }
      }
    }

    try {
      for (final entry in BackupEntries.ofData(data)) {
        final staged = File(BackupEntries.resolve(stagingDirPath, entry));
        if (!await staged.exists()) {
          continue;
        }
        final target = File(BackupEntries.resolve(homeDirPath, entry));
        final replaced = await target.exists();
        if (replaced) {
          await target.safeCopy(BackupEntries.resolve(replacedDirPath, entry));
        }
        copied[entry] = replaced;
        await staged.safeCopy(target.path);
      }
    } catch (_) {
      await putBack();
      rethrow;
    }
    return putBack;
  }

  Future<void> _clearReplacedProviderCaches(
    List<ClashProvider> previousProviders,
  ) async {
    final kept = (await database.clashProvidersDao.fileNames().get()).toSet();
    for (final provider in previousProviders) {
      if (kept.contains(provider.fileName)) {
        continue;
      }
      await File(await provider.path).safeDelete();
      await File(await provider.compiledPath).safeDelete();
    }
  }

  /// A restored source outdates the mrs compiled from the one it replaced.
  Future<void> _clearOutdatedCompiledRuleSets(
    List<ClashProvider> restored,
  ) async {
    for (final provider in restored) {
      if (!provider.isRemote) {
        await File(await provider.compiledPath).safeDelete();
      }
    }
  }
}
