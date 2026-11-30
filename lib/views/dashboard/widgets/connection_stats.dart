import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/providers/app.dart';
import 'package:fl_clash/views/dashboard/layout.dart';
import 'package:fl_clash/views/dashboard/style.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';

import 'card.dart';
import 'connections_table.dart';
import 'traffic_beat.dart';

class ConnectionStatsCard extends ConsumerStatefulWidget {
  const ConnectionStatsCard({super.key});

  @override
  ConsumerState<ConnectionStatsCard> createState() =>
      _ConnectionStatsCardState();
}

class _ConnectionStatsCardState extends ConsumerState<ConnectionStatsCard>
    with
        WidgetsBindingObserver,
        ActivePollingMixin<ConnectionStatsCard>,
        RouteMotionHoldMixin<ConnectionStatsCard>,
        ConnectionsPolling<ConnectionStatsCard>,
        TrafficBeatMixin<ConnectionStatsCard> {
  static const _inset = 8.0;
  late int _connections = connectionCount.value;
  late int _requests = ref.read(requestCountProvider);
  late int _queries = ref.read(dnsQueryCountProvider);

  @override
  void initState() {
    super.initState();
    connectionCount.addListener(_connectionsChanged);
    ref.listenManual(requestCountProvider, (_, _) => _countsChanged());
    ref.listenManual(dnsQueryCountProvider, (_, _) => _countsChanged());
  }

  @override
  void dispose() {
    connectionCount.removeListener(_connectionsChanged);
    super.dispose();
  }

  void _connectionsChanged() =>
      _countsChanged(immediately: ref.read(runTimeProvider) == null);

  void _countsChanged({bool immediately = false}) {
    showOnTrafficBeat(
      () => updateWhenRouteSettled(() {
        setState(() {
          _connections = connectionCount.value;
          _requests = ref.read(requestCountProvider);
          _queries = ref.read(dnsQueryCountProvider);
        });
      }),
      immediately: immediately,
    );
  }

  @override
  bool get pollsConnections => false;

  @override
  Widget build(BuildContext context) {
    final shape = AppShape.all(
      dashboardCardRadius(DashboardDensityScope.of(context)) - _inset,
    );
    return DashboardCard(
      semanticLabel: context.appLocalizations.connectionStats,
      padding: const EdgeInsets.all(_inset),
      child: Row(
        children: [
          _Stat(
            feed: DashboardFeed.connections,
            shape: shape,
            count: _Count(_connections),
          ),
          _Stat(
            feed: DashboardFeed.requests,
            shape: shape,
            count: _Count(_requests),
          ),
          _Stat(feed: DashboardFeed.dns, shape: shape, count: _Count(_queries)),
        ],
      ),
    );
  }
}

class _Count extends StatelessWidget {
  const _Count(this.count);

  final int count;

  @override
  Widget build(BuildContext context) {
    return Text(
      dashboardCount(count),
      maxLines: 1,
      style: DashboardText.figure(
        context,
        AppTextStyle.title2,
      ).copyWith(letterSpacing: 0),
    );
  }
}

class _Stat extends StatelessWidget {
  const _Stat({required this.feed, required this.shape, required this.count});

  final DashboardFeed feed;
  final OutlinedBorder shape;
  final Widget count;

  @override
  Widget build(BuildContext context) {
    return Expanded(
      child: Semantics(
        button: true,
        label: feed.label,
        child: FocusRing(
          shape: shape,
          child: InkWell(
            customBorder: shape,
            hoverColor: DashboardColors.of(context).tone,
            onTap: () => openDashboardFeed(context, feed),
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 10),
              child: Column(
                mainAxisAlignment: MainAxisAlignment.center,
                spacing: 2,
                children: [
                  count,
                  Text(
                    feed.label,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: DashboardText.label(context),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
