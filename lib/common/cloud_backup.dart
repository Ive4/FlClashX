import 'package:fl_clash/common/application_proxy.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';

const _platformScopes = 'applicationRulesByPlatform';
const _legacyPlatform = 'applicationAccessPlatform';

Map<String, Object?> cloudBackupConfig(Config config, String platform) {
  final settings = cloudPortableSettings({
    ...config.toJson(),
    'appSettingProps': config.appSettingProps.toJson(),
    'profileRouting': config.profileRouting.toJson(),
    'vpnProps': config.vpnProps.toJson(),
  });
  final access = _platformAccess(config.vpnProps.accessControlProps, platform);
  final routing = _platformRouting(config.profileRouting, platform);
  settings[_platformScopes] = {
    platform: {
      'access': access.toJson()
        ..remove('sort')
        ..remove('isFilterSystemApp')
        ..remove('isFilterNonInternetApp'),
      'routing': routing.toJson()..remove('enabledProfileIds'),
    },
  };
  return settings;
}

Map<String, Object?> cloudPortableSettings(Map<String, Object?> config) {
  final settings = {...config}
    ..remove('currentProfileId')
    ..remove(_platformScopes)
    ..remove(_legacyPlatform);
  const deviceFields = {
    'appSettingProps': ['applicationRuleSyncMode'],
    'profileRouting': [
      'enabledProfileIds',
      'applicationRoutes',
      'automaticApplicationRoutes',
    ],
    'vpnProps': ['accessControlProps'],
  };
  for (final entry in deviceFields.entries) {
    if (settings[entry.key] case final Map<String, Object?> section) {
      settings[entry.key] = {...section}
        ..removeWhere((key, _) => entry.value.contains(key));
    }
  }
  return settings;
}

Map<String, Object?> retainCloudApplicationScopes(
  Map<String, Object?> local,
  Map<String, Object?>? remote,
) {
  if (!local.containsKey(_platformScopes)) return local;
  return {
    ...local,
    _platformScopes: {..._scopesOf(remote), ..._scopesOf(local)},
  };
}

Map<String, Object?> _scopesOf(Map<String, Object?>? config) {
  final scopes = config?[_platformScopes];
  if (config?.containsKey(_platformScopes) ?? false) {
    if (scopes is Map<String, Object?>) return scopes;
    throw const FormatException('Invalid application rules by platform');
  }
  if (config?[_legacyPlatform] case final String platform) {
    final vpn = config?['vpnProps'];
    final routing = config?['profileRouting'];
    return {
      platform: {
        if (vpn is Map<String, Object?>) 'access': vpn['accessControlProps'],
        if (routing is Map<String, Object?>)
          'routing': {
            'applicationRoutes': routing['applicationRoutes'],
            'automaticApplicationRoutes': routing['automaticApplicationRoutes'],
          },
      },
    };
  }
  return const {};
}

({AccessControlProps access, ProfileRouting routing}) cloudApplicationRules(
  Config local,
  Map<String, Object?>? remote, {
  required String platform,
}) {
  final localAccess = local.vpnProps.accessControlProps;
  final localRouting = local.profileRouting;
  final mode = local.appSettingProps.applicationRuleSyncMode;
  final unchanged = (access: localAccess, routing: localRouting);
  if (mode == ApplicationRuleSyncMode.localOnly) return unchanged;
  final Map<String, Object?> scopes;
  try {
    scopes = _scopesOf(remote);
  } on FormatException {
    return unchanged;
  }
  final scope = scopes[platform];
  if (scope is! Map<String, Object?>) return unchanged;
  final access = _readAccess(scope['access'], platform);
  final routing = _readRouting(scope['routing'], platform);
  return (
    access: switch (mode) {
      ApplicationRuleSyncMode.merge when access != null => _mergeAccess(
        localAccess,
        access,
        platform,
      ),
      ApplicationRuleSyncMode.remoteOnly when access != null => access.copyWith(
        sort: localAccess.sort,
        isFilterSystemApp: localAccess.isFilterSystemApp,
        isFilterNonInternetApp: localAccess.isFilterNonInternetApp,
      ),
      _ => localAccess,
    },
    routing: switch (mode) {
      ApplicationRuleSyncMode.merge when routing != null => _mergeRouting(
        localRouting,
        routing,
        platform,
      ),
      ApplicationRuleSyncMode.remoteOnly when routing != null =>
        routing.copyWith(enabledProfileIds: localRouting.enabledProfileIds),
      _ => localRouting,
    },
  );
}

bool _isDesktop(String platform) =>
    platform == 'windows' || platform == 'macos';

final _packageName = RegExp(r'^[a-zA-Z_]\w*(\.[a-zA-Z_]\w*)*$');

String? _accessKey(String key, String platform) {
  if (_isDesktop(platform)) {
    return ApplicationIdentity.fromSelection(
      key,
      windows: platform == 'windows',
    )?.forRouting.selectionKey;
  }
  return _packageName.hasMatch(key) ? key : null;
}

String? _routeKey(String key, String platform) {
  if (_isDesktop(platform)) return _accessKey(key, platform);
  final prefix = '$platform:';
  if (!key.startsWith(prefix)) return null;
  return _packageName.hasMatch(key.substring(prefix.length)) ? key : null;
}

AccessControlProps _platformAccess(AccessControlProps access, String platform) {
  List<String> scoped(Iterable<String> keys) => {
    for (final key in keys)
      if (_accessKey(key, platform) case final String scoped) scoped,
  }.toList();
  final desktopRules = access.desktopRules;
  return access.copyWith(
    acceptList: scoped(access.acceptList),
    rejectList: scoped(access.rejectList),
    desktopRules: desktopRules == null || !_isDesktop(platform)
        ? null
        : {
            for (final entry in desktopRules.entries)
              if (_accessKey(entry.key, platform) case final String scoped)
                scoped: entry.value,
          },
  );
}

AccessControlProps? _readAccess(Object? raw, String platform) {
  if (raw is! Map<String, Object?> ||
      !(raw['acceptList'] is List ||
          raw['rejectList'] is List ||
          raw['desktopRules'] is Map)) {
    return null;
  }
  final AccessControlProps access;
  try {
    access = AccessControlProps.fromJson(raw);
  } on TypeError {
    return null;
  } on ArgumentError {
    return null;
  }
  final keys = [
    ...access.acceptList,
    ...access.rejectList,
    ...?access.desktopRules?.keys,
  ];
  if (keys.any((key) => _accessKey(key, platform) == null) ||
      (!_isDesktop(platform) && access.desktopRules != null)) {
    return null;
  }
  return _platformAccess(access, platform);
}

AccessControlProps _mergeAccess(
  AccessControlProps local,
  AccessControlProps remote,
  String platform,
) {
  final localKeys = {
    for (final key in [
      ...local.acceptList,
      ...local.rejectList,
      ...?local.desktopRules?.keys,
    ])
      _accessKey(key, platform),
  };
  final desktopAdditions = <String, bool>{};
  if (_isDesktop(platform)) {
    desktopAdditions.addEntries(
      remote.withDesktopRules.desktopRules!.entries.where(
        (entry) => !localKeys.contains(entry.key),
      ),
    );
  }
  return local.copyWith(
    acceptList: [
      ...local.acceptList,
      ...remote.acceptList.where((key) => !localKeys.contains(key)),
    ],
    rejectList: [
      ...local.rejectList,
      ...remote.rejectList.where((key) => !localKeys.contains(key)),
    ],
    desktopRules: desktopAdditions.isEmpty
        ? local.desktopRules
        : {...desktopAdditions, ...local.withDesktopRules.desktopRules!},
  );
}

ProfileRouting _platformRouting(ProfileRouting routing, String platform) {
  final routes = <String, List<ApplicationProxyTarget>>{};
  final automatic = <String>{};
  for (final entry in routing.applicationRoutes.entries) {
    final key = _routeKey(entry.key, platform);
    if (key == null || entry.value.isEmpty) continue;
    routes[key] = entry.value;
    automatic.remove(key);
    if (entry.value.length > 1 ||
        routing.automaticApplicationRoutes.contains(entry.key)) {
      automatic.add(key);
    }
  }
  return ProfileRouting(
    applicationRoutes: routes,
    automaticApplicationRoutes: automatic,
  );
}

ProfileRouting? _readRouting(Object? raw, String platform) {
  if (raw is! Map<String, Object?> || raw['applicationRoutes'] is! Map) {
    return null;
  }
  final ProfileRouting routing;
  try {
    routing = ProfileRouting.fromJson({
      'applicationRoutes': raw['applicationRoutes'],
      'automaticApplicationRoutes': raw['automaticApplicationRoutes'],
    });
  } on TypeError {
    return null;
  }
  if (routing.applicationRoutes.entries.any(
    (entry) => _routeKey(entry.key, platform) == null || entry.value.isEmpty,
  )) {
    return null;
  }
  return _platformRouting(routing, platform);
}

ProfileRouting _mergeRouting(
  ProfileRouting local,
  ProfileRouting remote,
  String platform,
) {
  final routes = {...local.applicationRoutes};
  final automatic = {...local.automaticApplicationRoutes};
  final localKeys = local.applicationRoutes.keys
      .map((key) => _routeKey(key, platform))
      .toSet();
  for (final entry in remote.applicationRoutes.entries) {
    if (localKeys.contains(entry.key)) continue;
    routes[entry.key] = entry.value;
    if (remote.automaticApplicationRoutes.contains(entry.key)) {
      automatic.add(entry.key);
    } else {
      automatic.remove(entry.key);
    }
  }
  return local.copyWith(
    applicationRoutes: routes,
    automaticApplicationRoutes: automatic,
  );
}
