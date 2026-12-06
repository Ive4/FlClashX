import 'dart:convert';
import 'dart:io';

import 'package:path/path.dart' as p;

import 'build_cache.dart';
import 'error.dart';
import 'fingerprint.dart';
import 'options.dart';
import 'target.dart';
import 'util.dart';

Future<BuildExecution> stageRustCore({
  required String rootDir,
  required Target target,
}) async {
  final config = BuildConfig.load(rootDir: rootDir);
  final lock = File(p.join(rootDir, 'core', 'meow-release.json'));
  final release = jsonDecode(await lock.readAsString()) as Map<String, dynamic>;
  final tag = release['tag'] as String;
  final asset = 'FlClashCore-${target.rustTriple}${target.executableExtension}';
  final hash = (release['sha256'] as Map<String, dynamic>)[asset];
  if (!RegExp(r'^v[0-9]+\.[0-9]+\.[0-9]+-f\.[0-9]+$').hasMatch(tag) ||
      hash is! String ||
      !RegExp(r'^[0-9a-f]{64}$').hasMatch(hash)) {
    throw BuildException('Invalid Rust Core release pin for $asset');
  }
  final output = p.join(
    rootDir,
    config.outputDir,
    target.platformDir,
    'FlClashCoreRust${target.executableExtension}',
  );
  final execution = await BuildCache(rootDir: rootDir).run(
    key: '${target.platformDir}-rust-core-release',
    fingerprint: () async {
      final fingerprint = FingerprintBuilder(rootDir: rootDir)
        ..addFile(lock.path)
        ..addValue('asset', asset)
        ..addValue('destination', output);
      return fingerprint.finishWithInputs();
    },
    primaryOutput: output,
    notice: BuildNotice(),
    build: () async {
      final client = HttpClient()
        ..connectionTimeout = const Duration(seconds: 30);
      final partial = File('$output.$pid.download');
      final url = Uri.https(
        'github.com',
        '/Ive4/meow-rs/releases/download/$tag/$asset',
      );
      try {
        await partial.parent.create(recursive: true);
        final response = await (await client.getUrl(url)).close();
        if (response.statusCode != HttpStatus.ok) {
          throw BuildException(
            'Downloading $asset from $tag returned HTTP ${response.statusCode}',
          );
        }
        await response
            .timeout(const Duration(minutes: 2))
            .pipe(partial.openWrite());
        if (await calcSha256(partial.path) != hash) {
          throw BuildException('SHA-256 mismatch for $asset from $tag');
        }
        if (!Platform.isWindows) runCommand('chmod', ['755', partial.path]);
        replaceFile(partial.path, output);
        return [output];
      } finally {
        client.close(force: true);
        if (await partial.exists()) await partial.delete();
      }
    },
  );
  if (!execution.rebuilt && await calcSha256(output) != hash) {
    throw BuildException('SHA-256 mismatch for cached $asset from $tag');
  }
  return execution;
}
