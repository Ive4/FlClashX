part of '../controller.dart';

/// Stays its creator's to dispose, also once a controller has loaded it.
final class CodeForgeDocument {
  CodeForgeDocument._(this._rope, [this._text]);

  final Rope _rope;
  final String? _text;

  static Future<CodeForgeDocument> openFile(String path) async =>
      CodeForgeDocument._(await Rope.openFile(path));

  static Future<CodeForgeDocument> fromUtf8(Uint8List bytes) async =>
      CodeForgeDocument._(await Rope.fromUtf8(bytes));

  static Future<CodeForgeDocument> fromText(String text) async {
    if (text.length < backgroundTextLength) {
      final document = normalizeRopeText(
        CodeForgeController.normalizeLineBreaks(text),
      );
      return CodeForgeDocument._(Rope(document), document);
    }
    return fromUtf8(await Isolate.run(() => utf8.encode(text)));
  }

  void dispose() => _rope.dispose();
}
