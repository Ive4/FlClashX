import 'package:fl_clash/models/connection_filter.dart';
import 'package:fl_clash/models/models.dart';
import 'package:flutter_test/flutter_test.dart';

TrackerInfo _connection(
  String id, {
  String path = '/opt/browser',
  String protocol = 'tcp',
  List<String> chains = const ['Tokyo', 'Proxy'],
  String rulePayload = 'example.com',
}) => TrackerInfo(
  id: id,
  start: DateTime.utc(2026),
  metadata: Metadata(process: 'browser', processPath: path, network: protocol),
  chains: chains,
  rule: 'DOMAIN',
  rulePayload: rulePayload,
);

void main() {
  List<ConnectionFilterOption> options(
    ConnectionFilterField field,
    List<TrackerInfo> items, {
    List<ConnectionFilterOption> selected = const [],
  }) =>
      connectionFilterOptions((field: field, items: items, selected: selected));

  test('connections match any choice in a field and every selected field', () {
    final active = _connection('active');
    final closed = _connection(
      'closed',
      path: '/usr/bin/browser',
    ).copyWith(closedAt: active.start.add(const Duration(seconds: 1)));
    final items = [
      active,
      closed,
      _connection('other-app', path: '/tmp/browser'),
      _connection('other-protocol', protocol: 'udp'),
      _connection('other-rule', rulePayload: 'another.example.com'),
      _connection('other-exit', chains: ['Tokyo West', 'Proxy East']),
    ];
    final filters = ConnectionFilters();
    addTearDown(filters.dispose);

    for (final option in options(ConnectionFilterField.app, [active, closed])) {
      filters.toggle(ConnectionFilterField.app, option);
    }
    filters.toggleExit('Proxy');
    filters.toggle(
      ConnectionFilterField.rule,
      options(ConnectionFilterField.rule, [active]).single,
    );
    filters.toggle(
      ConnectionFilterField.protocol,
      options(ConnectionFilterField.protocol, [active]).single,
    );

    expect(filters.apply(items), [active, closed]);
    expect(filters.apply(items, status: ConnectionStatus.closed), [closed]);
  });

  test(
    'app choices keep distinct paths and retain a choice outside the feed',
    () {
      final first = _connection('first');
      final second = _connection('second', path: '/usr/bin/browser');
      final choices = options(ConnectionFilterField.app, [second, first]);
      expect(choices.map((option) => option.label), ['browser', 'browser']);
      expect(choices.map((option) => option.path), [
        '/opt/browser',
        '/usr/bin/browser',
      ]);

      final filters = ConnectionFilters();
      addTearDown(filters.dispose);
      final selected = choices.first;
      filters.toggle(ConnectionFilterField.app, selected);
      expect(filters.apply([second]), isEmpty);
      expect(
        options(ConnectionFilterField.app, [
          second,
        ], selected: filters.selectedOf(ConnectionFilterField.app).toList()),
        choices,
      );
      filters.toggle(ConnectionFilterField.app, selected);
      expect(filters.apply([second]), [second]);
    },
  );
}
