import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/connection_filter.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/app.dart';
import 'package:fl_clash/providers/config.dart';
import 'package:fl_clash/ui/icons/icons.dart';
import 'package:fl_clash/views/dns_queries.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

part 'tracker_timeline.dart';

String _endpointText(String ip, String port) {
  if (ip.isEmpty) {
    return '';
  }
  if (port.isNotEmpty) {
    return '$ip:$port';
  }
  return ip;
}

PackageIcon? desktopTrackerIcon(TrackerInfo trackerInfo, double size) {
  final path = trackerInfo.metadata.processPath;
  if (path.isEmpty || !system.isDesktop) return null;
  return PackageIcon(packageName: path, size: size, desktop: true);
}

String connectionStatusLabel(BuildContext context, ConnectionStatus status) {
  final labels = context.appLocalizations;
  return switch (status) {
    ConnectionStatus.all => labels.connectionsAll,
    ConnectionStatus.active => labels.connectionsActive,
    ConnectionStatus.closed => labels.connectionClosed,
    ConnectionStatus.failed => labels.connectionsFailed,
  };
}

void showTrackerInfoDetail(
  BuildContext context,
  TrackerInfo trackerInfo,
  String title,
) {
  final container = ProviderScope.containerOf(context, listen: false);
  showInSheet<void>(
    context,
    builder: (_) => UncontrolledProviderScope(
      container: container,
      child: CommonScaffold(
        body: _TrackerDetail(trackerInfo: trackerInfo),
        title: title,
      ),
    ),
  );
}

class TrackerInfoItem extends ConsumerWidget {
  final TrackerInfo trackerInfo;
  final bool isLive;
  final bool compactTime;
  final Function(String)? onClickKeyword;
  final ValueChanged<String>? onExitSelected;
  final Widget? action;
  final String detailTitle;

  const TrackerInfoItem({
    super.key,
    required this.trackerInfo,
    this.isLive = false,
    this.compactTime = false,
    this.onClickKeyword,
    this.onExitSelected,
    this.action,
    required this.detailTitle,
  });

  @override
  Widget build(BuildContext context, ref) {
    final showIcon = ref.watch(
      patchClashConfigProvider.select(
        (state) =>
            state.findProcessMode == FindProcessMode.always && system.isAndroid,
      ),
    );
    return RecordListItem(
      onTap: () => showTrackerInfoDetail(context, trackerInfo, detailTitle),
      header: _buildHeader(context),
      body: _TrackerInfoBody(
        trackerInfo: trackerInfo,
        showIcon: showIcon,
        onClickKeyword: onClickKeyword,
        onExitSelected: onExitSelected,
      ),
    );
  }

  Widget _buildHeader(BuildContext context) {
    final network = Text(
      trackerInfo.metadata.network.toUpperCase(),
      style: AppTextStyle.caption1
          .of(context, emphasized: true)
          .copyWith(color: context.colorScheme.onSurfaceVariant),
    );
    if (!isLive) {
      final status = trackerInfo.connectionStatus;
      return RecordHeader(
        trailing: action,
        children: [
          RecordTimestamp(
            compactTime
                ? trackerInfo.start.showTime.trim()
                : trackerInfo.start.showFull,
          ),
          network,
          if (status != ConnectionStatus.active)
            RecordLabel(
              label: connectionStatusLabel(context, status),
              tone: status == ConnectionStatus.failed
                  ? RecordTone.error
                  : RecordTone.neutral,
            ),
        ],
      );
    }
    final color = context.colorScheme.onSurfaceVariant;
    WidgetSpan arrow(Glyph glyph) => WidgetSpan(
      alignment: PlaceholderAlignment.middle,
      child: GlyphIcon(glyph, size: 12, color: color),
    );
    return RecordHeader(
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 4,
        children: [
          Text.rich(
            TextSpan(
              children: [
                arrow(AppGlyphs.arrowUp),
                TextSpan(
                  text: ' ${(trackerInfo.uploadSpeed ?? 0).traffic.show}/s   ',
                ),
                arrow(AppGlyphs.arrowDown),
                TextSpan(
                  text: ' ${(trackerInfo.downloadSpeed ?? 0).traffic.show}/s',
                ),
              ],
            ),
          ),
          ?action,
        ],
      ),
      children: [
        Text(trackerInfo.start.getLastUpdateTimeDesc(context, compact: true)),
        network,
      ],
    );
  }
}

class _TrackerInfoBody extends StatelessWidget {
  final TrackerInfo trackerInfo;
  final bool showIcon;
  final Function(String)? onClickKeyword;
  final ValueChanged<String>? onExitSelected;

  const _TrackerInfoBody({
    required this.trackerInfo,
    required this.showIcon,
    this.onClickKeyword,
    this.onExitSelected,
  });

  Widget _buildTitle(RecordTextStyles styles) {
    final metadata = trackerInfo.metadata;
    final title = Text.rich(
      TextSpan(
        children: [
          TextSpan(
            text: _endpointText(trackerInfo.title, metadata.destinationPort),
            style: styles.title,
          ),
          if (metadata.host.isNotEmpty && metadata.destinationIP.isNotEmpty)
            TextSpan(
              text: '  ${metadata.destinationIP}',
              style: styles.secondary,
            ),
        ],
      ),
    );
    final process = metadata.process;
    final icon =
        desktopTrackerIcon(trackerInfo, 24) ??
        (showIcon && process.isNotEmpty
            ? PackageIcon(packageName: process, size: 24)
            : null);
    if (icon == null) {
      return title;
    }
    return Row(
      spacing: 8,
      children: [
        GestureDetector(
          onTap: () => onClickKeyword?.call(process),
          child: icon,
        ),
        Flexible(child: title),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final colorScheme = context.colorScheme;
    final styles = RecordTextStyles.of(context);
    final metadata = trackerInfo.metadata;
    final rule = connectionRuleText(trackerInfo);
    final source = [
      trackerInfo.progressText,
      _endpointText(metadata.sourceIP, metadata.sourcePort),
    ].where((text) => text.isNotEmpty).join('  ·  ');
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 4,
      children: [
        _buildTitle(styles),
        Wrap(
          spacing: 6,
          runSpacing: 4,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            if (rule.isNotEmpty) Text(rule, style: styles.secondary),
            for (final (index, chain) in trackerInfo.chains.reversed.indexed)
              Row(
                mainAxisSize: MainAxisSize.min,
                spacing: 6,
                children: [
                  if (index > 0 || rule.isNotEmpty) const RecordArrow(),
                  Flexible(
                    child: TonalChip(
                      label: chain,
                      color: context.raisedSurfaceLevel.colorOf(colorScheme),
                      foregroundColor: colorScheme.onSurfaceVariant,
                      onPressed: () =>
                          (onExitSelected ?? onClickKeyword)?.call(chain),
                    ),
                  ),
                ],
              ),
          ],
        ),
        if (source.isNotEmpty) Text(source, style: styles.secondary),
      ],
    );
  }
}

class TrackerInfoDetailView extends StatelessWidget {
  final TrackerInfo trackerInfo;
  final List<DnsQuery> dnsQueries;

  const TrackerInfoDetailView({
    super.key,
    required this.trackerInfo,
    this.dnsQueries = const [],
  });

  Widget _buildChains(BuildContext context) {
    return DetailRow(
      title: context.appLocalizations.proxyChains,
      value: Wrap(
        spacing: 6,
        runSpacing: 4,
        alignment: WrapAlignment.end,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          for (final (index, chain) in trackerInfo.chains.reversed.indexed)
            Row(
              mainAxisSize: MainAxisSize.min,
              spacing: 6,
              children: [
                if (index > 0) const RecordArrow(),
                Flexible(child: MetaChip(label: chain)),
              ],
            ),
        ],
      ),
    );
  }

  List<Widget> _buildRows(List<(String, String)> entries) {
    return [
      for (final (title, value) in entries)
        if (value.isNotEmpty) DetailRow.text(title: title, value: value),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final appLocalizations = context.appLocalizations;
    final metadata = trackerInfo.metadata;
    return CompactDetailText(
      child: ListView(
        padding: const EdgeInsets.symmetric(horizontal: 16).copyWith(
          bottom: 20 + context.bottomInset,
          top: context.sectionsTopPadding,
        ),
        children: [
          generateSection(
            title: appLocalizations.basicInfo,
            items: _buildRows([
              (appLocalizations.creationTime, trackerInfo.start.showFull),
              (
                appLocalizations.status,
                connectionStatusLabel(context, trackerInfo.connectionStatus),
              ),
              (appLocalizations.error, trackerInfo.failure?.message ?? ''),
              (appLocalizations.networkType, metadata.network),
              (appLocalizations.process, trackerInfo.progressText),
              (appLocalizations.rule, connectionRuleText(trackerInfo)),
              (appLocalizations.upload, trackerInfo.upload.traffic.show),
              (appLocalizations.download, trackerInfo.download.traffic.show),
            ]),
          ),
          generateSection(
            title: appLocalizations.address,
            items: _buildRows([
              (appLocalizations.host, metadata.host),
              (
                appLocalizations.source,
                _endpointText(metadata.sourceIP, metadata.sourcePort),
              ),
              (
                appLocalizations.destination,
                _endpointText(metadata.destinationIP, metadata.destinationPort),
              ),
              (
                appLocalizations.destinationGeoIP,
                metadata.destinationGeoIP.join(' '),
              ),
              (appLocalizations.destinationIPASN, metadata.destinationIPASN),
              (appLocalizations.remoteDestination, metadata.remoteDestination),
            ]),
          ),
          generateSection(
            title: appLocalizations.proxies,
            items: [
              ..._buildRows([
                (appLocalizations.specialProxy, metadata.specialProxy),
                (appLocalizations.specialRules, metadata.specialRules),
                (appLocalizations.dnsMode, metadata.dnsMode?.name ?? ''),
              ]),
              _buildChains(context),
            ],
          ),
          if (dnsQueries.isNotEmpty)
            generateSection(
              title: appLocalizations.dnsQueries,
              items: [
                for (final query in dnsQueries)
                  DecorationListItem(
                    title: Text(query.domain),
                    subtitle: Text(query.type),
                    onPressed: () => showDnsQueryDetail(context, query),
                  ),
              ],
            ),
        ],
      ),
    );
  }
}
