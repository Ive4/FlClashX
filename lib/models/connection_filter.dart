import 'package:flutter/foundation.dart';

import 'common.dart';
import 'connection_log.dart';

typedef ConnectionFilterOption = ({String value, String label, String? path});

enum ConnectionFilterField {
  app,
  exit,
  rule,
  protocol;

  String _valueOf(TrackerInfo info) {
    final metadata = info.metadata;
    return switch (this) {
      app =>
        metadata.processPath.isNotEmpty
            ? metadata.processPath
            : metadata.process,
      exit => info.chains.firstOrNull ?? '',
      rule => connectionRuleText(info),
      protocol => metadata.network.toUpperCase(),
    };
  }

  bool _matches(
    TrackerInfo info,
    Map<String, ConnectionFilterOption> selected,
  ) => this == exit
      ? info.chains.any(selected.containsKey)
      : selected.containsKey(_valueOf(info));
}

String connectionRuleText(TrackerInfo info) =>
    info.rulePayload.isEmpty ? info.rule : '${info.rule}(${info.rulePayload})';

class ConnectionFilters extends ChangeNotifier {
  final _selected =
      <ConnectionFilterField, Map<String, ConnectionFilterOption>>{};

  bool get isNotEmpty => _selected.isNotEmpty;

  Iterable<ConnectionFilterOption> selectedOf(ConnectionFilterField field) =>
      _selected[field]?.values ?? const [];

  bool contains(ConnectionFilterField field, String value) =>
      _selected[field]?.containsKey(value) ?? false;

  void toggle(ConnectionFilterField field, ConnectionFilterOption option) {
    final selected = _selected[field] ??= {};
    if (selected.remove(option.value) == null) {
      selected[option.value] = option;
    } else if (selected.isEmpty) {
      _selected.remove(field);
    }
    notifyListeners();
  }

  void toggleExit(String exit) => toggle(ConnectionFilterField.exit, (
    value: exit,
    label: exit,
    path: null,
  ));

  void clear() {
    if (!isNotEmpty) return;
    _selected.clear();
    notifyListeners();
  }

  List<TrackerInfo> apply(
    List<TrackerInfo> items, {
    ConnectionStatus status = ConnectionStatus.all,
  }) {
    if (status == ConnectionStatus.all && !isNotEmpty) return items;
    return [
      for (final info in items)
        if ((status == ConnectionStatus.all ||
                info.connectionStatus == status) &&
            _selected.entries.every(
              (entry) => entry.key._matches(info, entry.value),
            ))
          info,
    ];
  }
}

List<ConnectionFilterOption> connectionFilterOptions(
  ({
    ConnectionFilterField field,
    List<TrackerInfo> items,
    List<ConnectionFilterOption> selected,
  })
  request,
) {
  final (:field, :items, :selected) = request;
  final options = {for (final option in selected) option.value: option};
  for (final item in items) {
    if (field == ConnectionFilterField.exit) {
      for (final exit in item.chains) {
        if (exit.isNotEmpty) {
          options[exit] = (value: exit, label: exit, path: null);
        }
      }
      continue;
    }
    final value = field._valueOf(item);
    if (value.isEmpty || options.containsKey(value)) continue;
    final metadata = item.metadata;
    final label =
        field == ConnectionFilterField.app && metadata.process.isNotEmpty
        ? metadata.process
        : value;
    options[value] = (
      value: value,
      label: label,
      path: label == value ? null : value,
    );
  }
  return options.values.toList()..sort((a, b) {
    final labels = a.label.toLowerCase().compareTo(b.label.toLowerCase());
    return labels == 0 ? a.value.compareTo(b.value) : labels;
  });
}
