import 'dart:convert';
import 'dart:io';

import 'package:fl_clash/core/backup_codec.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as path;

const _codecOverride = 'FLCLASHX_TEST_RUST_BACKUP_CODEC';

void useRustBackupCodec() {
  TestWidgetsFlutterBinding.ensureInitialized();
  Directory? temporary;
  setUpAll(() async {
    final configured = Platform.environment[_codecOverride];
    if (configured != null) {
      final executable = path.absolute(configured);
      if (!await File(executable).exists()) {
        throw StateError(
          '$_codecOverride does not point to a file: $executable',
        );
      }
      backupCodecTestExecutable = executable;
    } else {
      final directory = await Directory.systemTemp.createTemp(
        'flclash-backup-codec-',
      );
      temporary = directory;
      backupCodecTestExecutable = await _buildPrivateBackupCodec(directory);
    }
  });
  tearDownAll(() async {
    backupCodecTestExecutable = null;
    await temporary?.delete(recursive: true);
  });
}

Future<String> _buildPrivateBackupCodec(Directory directory) async {
  final root = Directory.current.path;
  final crate = path.join(root, 'core', 'rust');
  final target = path.absolute(
    Platform.environment['CARGO_TARGET_DIR'] ?? path.join(crate, 'target'),
  );
  final lockFile = File(path.join(target, '.flclash-backup-codec.lock'));
  await lockFile.parent.create(recursive: true);
  final lock = await lockFile.open(mode: FileMode.append);
  try {
    await lock.lock(FileLock.blockingExclusive);
    final executable = await _buildBackupCodec(crate: crate, target: target);
    // Windows cannot relink the Cargo artifact while another suite runs it.
    final copy = await File(
      executable,
    ).copy(path.join(directory.path, path.basename(executable)));
    return copy.path;
  } finally {
    await lock.close();
  }
}

Future<String> _buildBackupCodec({
  required String crate,
  required String target,
}) async {
  final result = await Process.run(
    'cargo',
    [
      'build',
      '--locked',
      '--target-dir',
      target,
      '--bin',
      'FlClashCore',
      '--message-format=json-render-diagnostics',
    ],
    workingDirectory: crate,
    stdoutEncoding: utf8,
    stderrEncoding: utf8,
  );
  if (result.exitCode != 0) {
    throw StateError(
      'Building the Rust backup codec failed:\n${result.stderr}',
    );
  }
  for (final line in const LineSplitter().convert(result.stdout as String)) {
    if (jsonDecode(line) case {
      'reason': 'compiler-artifact',
      'target': {'name': 'FlClashCore'},
      'executable': final String executable,
    }) {
      return executable;
    }
  }
  throw StateError('Cargo did not report a FlClashCore executable.');
}
