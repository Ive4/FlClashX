import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:fl_clash/common/constant.dart';
import 'package:fl_clash/core/backup_codec.dart';
import 'package:fl_clash/core/desktop/backup_worker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as path;

void main() {
  late Directory directory;
  late File rust;
  late File manifest;

  setUp(() async {
    directory = await Directory.systemTemp.createTemp('flclash-worker-');
    rust = File(path.join(directory.path, 'FlClashCoreRust.exe'));
    manifest = File(path.join(directory.path, coreManifestName));
  });

  tearDown(() => directory.delete(recursive: true));

  Future<String> resolveWindowsWorker() => resolveDesktopBackupExecutable(
    applicationExecutable: path.join(directory.path, 'FlClashX.exe'),
    operatingSystem: 'windows',
  );

  String digest(String content) =>
      sha256.convert(utf8.encode(content)).toString();

  final backupError = isA<BackupCodecException>().having(
    (failure) => failure.code,
    'code',
    'internal',
  );

  test('uses the installed Windows Rust worker with matching bytes', () async {
    const contents = 'Windows Rust fixture';
    await rust.writeAsString(contents);
    await manifest.writeAsString(
      jsonEncode({'rustCoreSha256': digest(contents)}),
    );

    expect(await resolveWindowsWorker(), rust.path);
  });

  test('older Windows package uses the existing backup worker path', () async {
    await manifest.writeAsString(
      jsonEncode({'coreSha256': digest('Legacy fixture')}),
    );

    expect(
      await resolveWindowsWorker(),
      path.join(directory.path, 'FlClashCore.exe'),
    );
  });

  test(
    'present Rust worker without a package digest refuses to launch',
    () async {
      await rust.writeAsString('Unverified Rust fixture');

      await expectLater(resolveWindowsWorker(), throwsA(backupError));
    },
  );

  test('changed Rust bytes refuse to launch without a fallback', () async {
    await manifest.writeAsString(
      jsonEncode({'rustCoreSha256': digest('Original Rust fixture')}),
    );
    await rust.writeAsString('Changed Rust fixture');

    await expectLater(resolveWindowsWorker(), throwsA(backupError));
  });

  test('a package with a missing expected Rust worker fails closed', () async {
    await manifest.writeAsString(
      jsonEncode({'rustCoreSha256': digest('Missing Rust fixture')}),
    );

    await expectLater(resolveWindowsWorker(), throwsA(backupError));
  });

  test(
    'macOS looks for the code-signed sibling inside Contents/MacOS',
    () async {
      final bin = Directory(
        path.join(directory.path, 'FlClashX.app', 'Contents', 'MacOS'),
      );
      await bin.create(recursive: true);
      final rustWorker = File(path.join(bin.path, 'FlClashCoreRust'));
      final executable = path.join(bin.path, 'FlClashX');
      await rustWorker.writeAsString('macOS Rust fixture');

      expect(
        await resolveDesktopBackupExecutable(
          applicationExecutable: executable,
          operatingSystem: 'macos',
        ),
        rustWorker.path,
      );

      await rustWorker.delete();
      expect(
        await resolveDesktopBackupExecutable(
          applicationExecutable: executable,
          operatingSystem: 'macos',
        ),
        path.join(bin.path, 'FlClashCore'),
      );
    },
  );
}
