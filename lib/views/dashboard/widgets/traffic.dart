import 'dart:math' as math;

import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/ui/icons/icons.dart';
import 'package:fl_clash/views/dashboard/layout.dart';
import 'package:fl_clash/views/dashboard/style.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';

import 'card.dart';

const _profilesPerPage = 4;
const _tileGap = 8.0;
const _tilePadding = EdgeInsets.symmetric(horizontal: 8, vertical: 6);
const _lineGap = 3.0;

class NetworkSpeedCard extends ConsumerWidget {
  const NetworkSpeedCard({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final localizations = context.appLocalizations;
    final enabled = ref.watch(enabledProfileIdsProvider).toSet();
    final profiles = [
      for (final profile in ref.watch(profilesProvider))
        if (enabled.contains(profile.id)) profile,
    ];
    final groupNames = <int, List<String>>{};
    if (profiles.isNotEmpty) {
      final singleProfile = profiles.singleOrNull?.id;
      for (final group in ref.watch(groupsProvider)) {
        if (group.hidden == true || group.name == 'GLOBAL') continue;
        final scopedId = profileIdOfOutbound(group.name);
        final id = scopedId ?? singleProfile;
        if (id == null || !enabled.contains(id)) continue;
        final name = scopedId == null
            ? group.name
            : group.name.substring(profileOutboundPrefix(scopedId).length);
        (groupNames[id] ??= []).add(name);
      }
    }
    return DashboardCard(
      semanticLabel: localizations.networkSpeed,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: _tileGap,
        children: [
          DashboardCardHeader(
            glyph: AppGlyphs.speed,
            title: localizations.networkSpeed,
          ),
          if (profiles.isEmpty)
            Text(
              localizations.noEnabledProfiles,
              style: DashboardText.label(context),
            )
          else
            _ProfileGrid(profiles: profiles, groupNames: groupNames),
        ],
      ),
    );
  }
}

class _ProfileGrid extends StatelessWidget {
  const _ProfileGrid({required this.profiles, required this.groupNames});

  final List<Profile> profiles;
  final Map<int, List<String>> groupNames;

  @override
  Widget build(BuildContext context) {
    final density = DashboardDensityScope.of(context);
    final groupLines = density.isCompact ? 1 : 2;
    final rateStyle = density.isCompact
        ? AppTextStyle.caption1
        : AppTextStyle.subheadline;
    final columns = math.min(
      density.isDesktop ? _profilesPerPage : 2,
      profiles.length,
    );
    final scaler = MediaQuery.textScalerOf(context);
    double lineHeight(AppTextStyle style) =>
        (scaler.scale(style.size) * style.leading / style.size).ceilToDouble();
    return LayoutBuilder(
      builder: (context, constraints) {
        final tileWidth =
            (constraints.maxWidth - _tileGap * (columns - 1)) / columns;
        final pairedRates = tileWidth >= 174 * scaler.scale(1);
        final rateLines = pairedRates ? 1 : 2;
        final tileHeight =
            _tilePadding.vertical +
            lineHeight(AppTextStyle.footnote) +
            rateLines * lineHeight(rateStyle) +
            lineHeight(AppTextStyle.caption2) +
            groupLines * lineHeight(AppTextStyle.caption1) +
            (rateLines + 2) * _lineGap;

        Widget page(int index) => Align(
          alignment: AlignmentDirectional.topStart,
          child: Wrap(
            spacing: _tileGap,
            runSpacing: _tileGap,
            children: [
              for (final profile
                  in profiles
                      .skip(index * _profilesPerPage)
                      .take(_profilesPerPage))
                SizedBox(
                  key: ValueKey(profile.id),
                  width: tileWidth,
                  height: tileHeight,
                  child: _ProfileTile(
                    profile: profile,
                    groups: groupNames[profile.id] ?? const [],
                    groupLines: groupLines,
                    pairedRates: pairedRates,
                    rateStyle: rateStyle,
                  ),
                ),
            ],
          ),
        );

        if (profiles.length <= _profilesPerPage) return page(0);
        final rows = (_profilesPerPage / columns).ceil();
        return _ProfilePages(
          pageCount: (profiles.length / _profilesPerPage).ceil(),
          height: rows * tileHeight + (rows - 1) * _tileGap,
          page: page,
        );
      },
    );
  }
}

class _ProfilePages extends StatefulWidget {
  const _ProfilePages({
    required this.pageCount,
    required this.height,
    required this.page,
  });

  final int pageCount;
  final double height;
  final Widget Function(int) page;

  @override
  State<_ProfilePages> createState() => _ProfilePagesState();
}

class _ProfilePagesState extends State<_ProfilePages> {
  final _controller = PageController();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => SizedBox(
    height: widget.height + _tileGap,
    child: Scrollbar(
      controller: _controller,
      thumbVisibility: true,
      thickness: 3,
      scrollbarOrientation: ScrollbarOrientation.bottom,
      child: PageView.builder(
        controller: _controller,
        scrollBehavior: const BaseScrollBehavior(),
        itemCount: widget.pageCount,
        itemBuilder: (_, index) => Padding(
          padding: const EdgeInsets.only(bottom: _tileGap),
          child: widget.page(index),
        ),
      ),
    ),
  );
}

class _ProfileTile extends ConsumerWidget {
  const _ProfileTile({
    required this.profile,
    required this.groups,
    required this.groupLines,
    required this.pairedRates,
    required this.rateStyle,
  });

  final Profile profile;
  final List<String> groups;
  final int groupLines;
  final bool pairedRates;
  final AppTextStyle rateStyle;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final stats = ref.watch(
      profileProxyTrafficProvider.select((state) => state[profile.id]),
    );
    final rate = stats?.rate ?? const Traffic();
    final total = stats?.total ?? const Traffic();
    final localizations = context.appLocalizations;
    final colorScheme = context.colorScheme;
    final upload = _ProfileRate(
      glyph: AppGlyphs.arrowUp,
      label: localizations.upload,
      bytes: rate.up,
      textStyle: rateStyle,
      color: colorScheme.onSurfaceVariant,
    );
    final download = _ProfileRate(
      glyph: AppGlyphs.arrowDown,
      label: localizations.download,
      bytes: rate.down,
      textStyle: rateStyle,
      color: rate.down > 0 ? colorScheme.primary : colorScheme.onSurfaceVariant,
    );
    return DashboardBlock(
      radius: DashboardCorner.block,
      padding: _tilePadding,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: _lineGap,
        children: [
          TooltipLabel(
            profile.realLabel,
            maxLines: 1,
            style: AppTextStyle.footnote.of(context, emphasized: true),
          ),
          if (pairedRates)
            Row(
              spacing: _tileGap,
              children: [
                Expanded(child: upload),
                Expanded(child: download),
              ],
            )
          else ...[
            upload,
            download,
          ],
          TooltipLabel(
            localizations.trafficTotal(dashboardTraffic(total.up + total.down)),
            maxLines: 1,
            style: AppTextStyle.caption2
                .of(context)
                .toTabular
                .copyWith(color: colorScheme.onSurfaceVariant),
          ),
          if (groups.isNotEmpty)
            _ProfileGroups(groups: groups, maxLines: groupLines),
        ],
      ),
    );
  }
}

class _ProfileGroups extends StatelessWidget {
  const _ProfileGroups({required this.groups, required this.maxLines});

  final List<String> groups;
  final int maxLines;

  @override
  Widget build(BuildContext context) {
    final names = groups.join(' · ');
    final style = AppTextStyle.caption1
        .of(context)
        .copyWith(color: context.colorScheme.onSurfaceVariant);
    if (maxLines > 1 || groups.length == 1) {
      return TooltipLabel(names, maxLines: maxLines, style: style);
    }
    return LayoutBuilder(
      builder: (context, constraints) {
        final label = Text(
          names,
          maxLines: 1,
          textScaler: MediaQuery.textScalerOf(context),
          style: style,
        );
        if (MeasureScope.of(context).computeTextSize(label).width <=
            constraints.maxWidth) {
          return label;
        }
        return Tooltip(
          message: names,
          child: Text(
            groups.first,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: style,
          ),
        );
      },
    );
  }
}

class _ProfileRate extends StatelessWidget {
  const _ProfileRate({
    required this.glyph,
    required this.label,
    required this.bytes,
    required this.textStyle,
    required this.color,
  });

  final Glyph glyph;
  final String label;
  final num bytes;
  final AppTextStyle textStyle;
  final Color color;

  @override
  Widget build(BuildContext context) {
    final speed = bytes.traffic;
    final figure = DashboardText.figure(context, textStyle);
    return Semantics(
      label: '$label ${speed.value} ${speed.unit}/s',
      excludeSemantics: true,
      child: Row(
        spacing: 4,
        children: [
          GlyphIcon(glyph, size: 12, color: color),
          Expanded(
            child: FittedBox(
              fit: BoxFit.scaleDown,
              alignment: AlignmentDirectional.centerStart,
              child: Text.rich(
                TextSpan(
                  text: speed.value,
                  children: [
                    TextSpan(
                      text: ' ${speed.unit}/s',
                      style: AppTextStyle.caption2.of(context).toTabular,
                    ),
                  ],
                ),
                maxLines: 1,
                style: figure,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
