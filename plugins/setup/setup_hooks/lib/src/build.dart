import 'dart:io';

import 'package:logging/logging.dart';
import 'package:path/path.dart' as p;

import 'build_cache.dart';
import 'desktop_builder.dart';
import 'fingerprint.dart';
import 'go_builder.dart';
import 'helper_builder.dart';
import 'macos_toolchain.dart';
import 'options.dart';
import 'rust_core_builder.dart';
import 'target.dart';
import 'util.dart';

final _log = Logger('setup_hooks');

class BuildRequest {
  const BuildRequest({
    required this.rootDir,
    required this.target,
    this.harnessDir,
    this.environment = const {},
  });

  final String rootDir;
  final Target target;

  final String? harnessDir;
  final Map<String, String> environment;
}

class BuildReport {
  const BuildReport({
    required this.inputs,
    required this.outputs,
    required this.rebuilt,
  });

  final List<String> inputs;
  final List<String> outputs;
  final bool rebuilt;

  /// A directory dependency hashes child names, not content, so a deleted
  /// artifact still reruns the hook without rereading the Core.
  List<String> get outputDirectories =>
      {for (final output in outputs) p.dirname(output)}.toList()..sort();
}

/// The Helper embeds the Core's SHA256, so the Core is built first.
Future<BuildReport> buildPlatform(BuildRequest request) async {
  final stopwatch = Stopwatch()..start();
  final target = request.target;
  final rootDir = request.rootDir;
  final config = BuildConfig.load(rootDir: rootDir);
  final cache = BuildCache(rootDir: rootDir);
  final notice = BuildNotice();
  final harnessInputs = switch (request.harnessDir) {
    null => const <String>[],
    final dir => collectPackageInputs(dir),
  };
  final environment = {...Platform.environment, ...request.environment};
  environment.addAll(macosBuildEnvironment(target, environment: environment));

  final core = await GoBuilder(
    rootDir: rootDir,
    config: config,
    cache: cache,
    notice: notice,
    harnessInputs: harnessInputs,
  ).build(target);
  final rustEnabled =
      environment['CARGO_FLCLASH_BUILD_RUST_CORE'] ??
      environment['FLCLASH_BUILD_RUST_CORE'];
  final rustCore = rustEnabled == 'true'
      ? await RustCoreBuilder(
          rootDir: rootDir,
          config: config,
          cache: cache,
          notice: notice,
          harnessInputs: harnessInputs,
          environment: environment,
        ).build(target)
      : null;
  final cores = [core, ?rustCore];
  final desktop = await DesktopBuilder(
    rootDir: rootDir,
    config: config,
    cache: cache,
    notice: notice,
    harnessInputs: harnessInputs,
    environment: {
      for (final key in const [
        'SDKROOT',
        'DEVELOPER_DIR',
        'MACOSX_DEPLOYMENT_TARGET',
      ])
        if (environment[key] case final String value) key: value,
    },
  ).build(target);
  if (!target.hasHelper) {
    _log.info('Done in ${stopwatch.elapsed}: ${core.primaryOutput}');
    return _report([...cores, desktop]);
  }

  final coreSha256 = await calcSha256(core.primaryOutput);
  final rustCoreSha256 = rustCore == null
      ? null
      : await calcSha256(rustCore.primaryOutput);
  final helper = await HelperBuilder(
    rootDir: rootDir,
    config: config,
    cache: cache,
    notice: notice,
    harnessInputs: harnessInputs,
  ).build(target, coreSha256, rustCoreSha256: rustCoreSha256 ?? '');
  final manifestPath = p.join(
    rootDir,
    config.outputDir,
    target.platformDir,
    coreManifestName,
  );
  writeCoreManifest(
    path: manifestPath,
    coreSha256: coreSha256,
    rustCoreSha256: rustCoreSha256,
  );

  _log.info(
    'Done in ${stopwatch.elapsed}: ${core.primaryOutput}, '
    '${helper.primaryOutput}',
  );
  return _report([...cores, helper, desktop], extraOutputs: [manifestPath]);
}

BuildReport _report(
  List<BuildExecution> results, {
  List<String> extraOutputs = const [],
}) {
  final inputs = <String>{};
  final outputs = <String>{};
  for (final result in results) {
    inputs.addAll(result.inputs);
    outputs.addAll(result.outputs);
  }
  outputs.addAll(extraOutputs);
  return BuildReport(
    inputs: inputs.toList()..sort(),
    outputs: outputs.toList()..sort(),
    rebuilt: results.any((result) => result.rebuilt),
  );
}
