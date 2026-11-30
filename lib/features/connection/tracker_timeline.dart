part of 'tracker_info_item.dart';

class _TrackerDetail extends ConsumerStatefulWidget {
  final TrackerInfo trackerInfo;

  const _TrackerDetail({required this.trackerInfo});

  @override
  ConsumerState<_TrackerDetail> createState() => _TrackerDetailState();
}

class _TrackerDetailState extends ConsumerState<_TrackerDetail> {
  late var _trackerInfo = widget.trackerInfo;
  final _dnsQueriesById = <int, DnsQuery>{};
  var _showTimeline = true;

  @override
  Widget build(BuildContext context) {
    final labels = context.appLocalizations;
    final latest = ref.watch(
      requestsProvider.select((log) => log[widget.trackerInfo.id]),
    );
    _trackerInfo = latest ?? _trackerInfo;
    final queryIds = _trackerInfo.dnsQueries.toSet();
    if (queryIds.isNotEmpty) {
      for (final query in ref.watch(dnsQueriesProvider).list) {
        if (queryIds.contains(query.id)) _dnsQueriesById[query.id] = query;
      }
    }
    final queries = [for (final id in queryIds) ?_dnsQueriesById[id]]
      ..sort((a, b) => a.time.compareTo(b.time));

    return Column(
      children: [
        Padding(
          padding: EdgeInsets.fromLTRB(
            16,
            context.contentTopPadding + 4,
            16,
            4,
          ),
          child: SegmentedControl<bool>(
            segments: [(true, labels.timeline), (false, labels.basicInfo)],
            value: _showTimeline,
            onChanged: (value) => setState(() => _showTimeline = value),
          ),
        ),
        Expanded(
          child: TopInsetScope(
            inset: 12,
            child: _showTimeline
                ? _TrackerTimeline(trackerInfo: _trackerInfo, queries: queries)
                : TrackerInfoDetailView(
                    trackerInfo: _trackerInfo,
                    dnsQueries: queries,
                  ),
          ),
        ),
      ],
    );
  }
}

class _TrackerTimeline extends StatelessWidget {
  final TrackerInfo trackerInfo;
  final List<DnsQuery> queries;

  const _TrackerTimeline({required this.trackerInfo, required this.queries});

  Widget _step(
    BuildContext context, {
    required Glyph glyph,
    required String title,
    List<String> notes = const [],
    DateTime? time,
    bool failed = false,
    VoidCallback? onPressed,
  }) {
    final subtitle = [
      ...notes.where((note) => note.isNotEmpty),
      if (time != null) time.showFull,
    ].join(' · ');
    final colors = context.colorScheme;
    return DecorationListItem(
      leading: GlyphIcon(
        glyph,
        color: failed ? colors.error : colors.onSurfaceVariant,
      ),
      title: Text(title),
      subtitle: subtitle.isEmpty ? null : Text(subtitle),
      onPressed: onPressed,
    );
  }

  @override
  Widget build(BuildContext context) {
    final labels = context.appLocalizations;
    final info = trackerInfo;
    final rule = connectionRuleText(info);
    final closedAt = info.closedAt;
    final failure = info.failure;
    final endpoint = _endpointText(info.title, info.metadata.destinationPort);
    final destination = [
      info.metadata.network.toUpperCase(),
      endpoint,
    ].where((text) => text.isNotEmpty).join(' ');
    return CompactDetailText(
      child: ListView(
        padding: EdgeInsets.fromLTRB(
          16,
          context.contentTopPadding,
          16,
          20 + context.bottomInset,
        ),
        children: [
          generateGroup([
            for (final query in queries)
              _step(
                context,
                glyph: AppGlyphs.dns,
                title: query.domain,
                notes: [
                  query.type,
                  if (query.cached) labels.cache,
                  if (query.hasFailureRcode) query.rcode,
                  query.summary,
                ],
                time: query.time,
                failed: query.isFailed,
                onPressed: () => showDnsQueryDetail(context, query),
              ),
            if (rule.isNotEmpty)
              _step(
                context,
                glyph: AppGlyphs.rules,
                title: rule,
                notes: [labels.rule],
              ),
            if (info.chains.isNotEmpty)
              _step(
                context,
                glyph: AppGlyphs.link,
                title: info.chains.reversed.join(' → '),
                notes: [labels.proxyChains],
              ),
            if (failure == null)
              _step(
                context,
                glyph: AppGlyphs.connections,
                title: destination.isEmpty ? labels.connection : destination,
                notes: [labels.creationTime],
                time: info.start,
              ),
            _step(
              context,
              glyph: failure != null ? AppGlyphs.error : AppGlyphs.clock,
              title: connectionStatusLabel(context, info.connectionStatus),
              notes: [
                if (failure != null) ...[destination, failure.message],
              ],
              time: failure == null ? closedAt : closedAt ?? info.start,
              failed: failure != null,
            ),
          ]),
          generateSection(
            title: labels.traffic,
            items: [
              DetailRow.text(
                title: labels.download,
                value: info.download.traffic.show,
              ),
              DetailRow.text(
                title: labels.upload,
                value: info.upload.traffic.show,
              ),
            ],
          ),
        ],
      ),
    );
  }
}
