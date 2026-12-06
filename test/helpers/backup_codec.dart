import 'dart:ffi';
import 'dart:io';

import 'package:fl_clash/core/backup_codec.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as path;
import 'package:setup_hooks/setup_hooks.dart';

const _codecOverride = 'FLCLASHX_TEST_RUST_BACKUP_CODEC';

class _ReleaseHttpOverrides extends HttpOverrides {}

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
      final target = switch (Abi.current()) {
        Abi.windowsX64 => Target.windowsAmd64,
        Abi.windowsArm64 => Target.windowsArm64,
        Abi.macosX64 => Target.macosAmd64,
        Abi.macosArm64 => Target.macosArm64,
        Abi.linuxX64 => Target.linuxAmd64,
        Abi.linuxArm64 => Target.linuxArm64,
        final abi => throw UnsupportedError('No Rust Core for $abi'),
      };
      final artifact = await HttpOverrides.runWithHttpOverrides(
        () => stageRustCore(rootDir: Directory.current.path, target: target),
        _ReleaseHttpOverrides(),
      );
      final executable = await File(
        artifact.primaryOutput,
      ).copy(path.join(directory.path, path.basename(artifact.primaryOutput)));
      if (!Platform.isWindows) {
        final chmod = await Process.run('chmod', ['755', executable.path]);
        if (chmod.exitCode != 0) throw StateError(chmod.stderr.toString());
      }
      backupCodecTestExecutable = executable.path;
    }
  });
  tearDownAll(() async {
    backupCodecTestExecutable = null;
    await temporary?.delete(recursive: true);
  });
}
