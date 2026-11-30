import 'dart:async';
import 'dart:io' as io;

import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';
import 'package:flutter/foundation.dart';

typedef DAVClientFactory = DAVClient Function(DAVProps props);
typedef DAVBackupSnapshot = ({
  String? archivePath,
  String? etag,
  bool createOnly,
});

class DAVClient {
  DAVClient(DAVProps dav)
    : _transport = DAVTransport(
        uri: dav.uri,
        user: dav.user,
        password: dav.password,
      ),
      fileName = dav.fileName;

  final DAVTransport _transport;
  final String fileName;

  Future<bool> ping() async {
    try {
      await _transport.options('/');
      return true;
    } catch (e) {
      commonPrint.log(
        'dav ping error ${e.toString()}',
        logLevel: LogLevel.warning,
      );
      return false;
    }
  }

  String get root => '/FlClashX';

  String get backupFile => '$root/$fileName';

  Future<void> upload(String localPath, {DAVBackupSnapshot? previous}) async {
    await _transport.mkcol(root);
    await _transport.put(
      backupFile,
      await io.File(localPath).readAsBytes(),
      ifMatch: previous?.etag,
      createOnly: previous?.createOnly ?? false,
    );
  }

  Future<void> download(String localPath) async {
    await _download(localPath, allowMissing: false);
  }

  Future<DAVBackupSnapshot> downloadIfExists(String localPath) =>
      _download(localPath, allowMissing: true);

  Future<DAVBackupSnapshot> _download(
    String localPath, {
    required bool allowMissing,
  }) async {
    final file = io.File(localPath);
    try {
      final (:bytes, :etag) = await _transport.getWithMetadata(backupFile);
      await file.safeWriteAsBytes(bytes);
      return (archivePath: localPath, etag: etag, createOnly: false);
    } on DAVException catch (error) {
      if (error.statusCode != io.HttpStatus.notFound) rethrow;
    }
    try {
      final bytes = await _transport.get('/FlClash/$fileName');
      await file.safeWriteAsBytes(bytes);
      return (archivePath: localPath, etag: null, createOnly: true);
    } on DAVException catch (error) {
      if (!allowMissing || error.statusCode != io.HttpStatus.notFound) rethrow;
      return (archivePath: null, etag: null, createOnly: true);
    }
  }
}

class DAVConnectionController extends ValueNotifier<bool?> {
  DAVConnectionController({DAVClientFactory? createClient})
    : _createClient = createClient ?? DAVClient.new,
      super(null);

  final DAVClientFactory _createClient;

  DAVProps? _lastProps;
  bool _hasUpdated = false;
  int _requestId = 0;
  bool _disposed = false;

  DAVClient? client;

  Future<void> update(DAVProps? props) async {
    final nextClient = props == null ? null : _createClient(props);
    client = nextClient;

    final rawProps = props?.copyWith(fileName: '');
    final rawLastProps = _lastProps?.copyWith(fileName: '');
    final isSameCredentials = _hasUpdated && rawProps == rawLastProps;
    _lastProps = props;
    _hasUpdated = true;
    if (isSameCredentials) {
      return;
    }

    final requestId = ++_requestId;
    value = null;
    final result = await nextClient?.ping() ?? false;
    if (!_disposed && requestId == _requestId) {
      value = result;
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _requestId++;
    super.dispose();
  }
}
