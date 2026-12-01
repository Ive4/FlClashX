import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:fl_clash/common/constant.dart' show coreManifestName;
import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:path/path.dart' as path;

import '../backup_codec.dart' show backupMaxWireBytes, BackupCodecException;
import '../engine.dart';
import 'core_manifest.dart';

Future<Uint8List> runDesktopBackupWorker(
  Uint8List input, {
  String? executable,
  Duration timeout = const Duration(minutes: 5),
}) async {
  final binary =
      executable ??
      await resolveDesktopBackupExecutable(
        applicationExecutable: Platform.resolvedExecutable,
        operatingSystem: Platform.operatingSystem,
      );
  // This mode exits after one codec request, before any proxy lifecycle starts.
  final process = await Process.start(binary, ['--backup-codec']);
  var exited = false;
  final exitCode = process.exitCode.then((code) {
    exited = true;
    return code;
  });
  try {
    final result = await Future.wait<Object>([
      _readOutput(process.stdout),
      process.stderr.drain<void>().then((_) => true),
      exitCode,
      (() async {
        process.stdin.add(input);
        await process.stdin.close();
        return true;
      })(),
    ], eagerError: true).timeout(timeout);
    if (result[2] != 0) throw const BackupCodecException('internal');
    return result[0] as Uint8List;
  } finally {
    if (!exited) {
      process.kill();
      await exitCode.timeout(const Duration(seconds: 10));
    }
  }
}

@visibleForTesting
Future<String> resolveDesktopBackupExecutable({
  required String applicationExecutable,
  required String operatingSystem,
}) async {
  final directory = path.dirname(applicationExecutable);
  final extension = operatingSystem == 'windows' ? '.exe' : '';
  final rustPath = path.join(
    directory,
    '${CoreEngine.rust.executableStem}$extension',
  );

  // macOS stages and signs this sibling inside the app bundle.
  final usesManifest = operatingSystem != 'macos';
  final expectedHash = usesManifest
      ? await CoreManifest.readCoreSha256(
          path: path.join(directory, coreManifestName),
          engine: CoreEngine.rust,
        )
      : null;
  final type = await FileSystemEntity.type(rustPath, followLinks: false);
  if (type == FileSystemEntityType.notFound && expectedHash == null) {
    return path.join(directory, '${CoreEngine.go.executableStem}$extension');
  }
  if (type != FileSystemEntityType.file ||
      (usesManifest && expectedHash == null)) {
    throw const BackupCodecException('internal');
  }
  if (expectedHash != null) {
    try {
      final digest = await sha256.bind(File(rustPath).openRead()).first;
      if (digest.toString() != expectedHash) {
        throw const BackupCodecException('internal');
      }
    } on FileSystemException {
      throw const BackupCodecException('internal');
    }
  }
  return rustPath;
}

Future<Uint8List> _readOutput(Stream<List<int>> stream) async {
  final bytes = BytesBuilder(copy: false);
  await for (final chunk in stream) {
    if (bytes.length + chunk.length > backupMaxWireBytes) {
      throw const BackupCodecException('tooLarge');
    }
    bytes.add(chunk);
  }
  return bytes.takeBytes();
}
