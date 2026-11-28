import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:material_ui/material_ui.dart';
import 'package:super_sliver_list/super_sliver_list.dart';

import 'tracker_info_item.dart';
import 'tracker_info_table.dart';

class TrackerInfoListController extends ValueNotifier<TrackerInfosState> {
  TrackerInfoListController() : super(const TrackerInfosState());

  var _pointerOverRows = false;
  List<TrackerInfo>? _pendingWhileHovered;

  void search(String query) {
    value = value.copyWith(query: query);
  }

  void updateKeywords(List<String> keywords) {
    value = value.copyWith(keywords: keywords);
  }

  void setTrackerInfos(List<TrackerInfo> trackerInfos) {
    if (_pointerOverRows && value.autoScrollToEnd) {
      _pendingWhileHovered = trackerInfos;
      return;
    }
    if (identical(trackerInfos, value.trackerInfos)) {
      return;
    }
    value = value.copyWith(
      trackerInfos: value.autoScrollToEnd
          ? trackerInfos
          : retainTrimmedHead(
              value.trackerInfos,
              trackerInfos,
              pausedMaxRequestsLength,
              keyOf: (trackerInfo) => trackerInfo.id,
            ),
    );
  }

  void setAutoScrollToEnd(bool autoScrollToEnd) {
    value = value.copyWith(autoScrollToEnd: autoScrollToEnd);
    if (!autoScrollToEnd) _applyPending();
  }

  void resumeAutoScrollToEnd(List<TrackerInfo> trackerInfos) {
    if (_pointerOverRows) {
      _pendingWhileHovered = trackerInfos;
      value = value.copyWith(autoScrollToEnd: true);
    } else {
      value = value.copyWith(autoScrollToEnd: true, trackerInfos: trackerInfos);
    }
  }

  void _applyPending() {
    final pending = _pendingWhileHovered;
    _pendingWhileHovered = null;
    if (pending != null) setTrackerInfos(pending);
  }

  void releasePointerHold({bool discard = false}) {
    _pointerOverRows = false;
    if (discard) {
      _pendingWhileHovered = null;
    } else {
      _applyPending();
    }
  }

  Widget holdRowsOnHover(Widget child) {
    if (!system.isDesktop) return child;
    return MouseRegion(
      onEnter: (event) {
        if (event.kind == PointerDeviceKind.mouse) _pointerOverRows = true;
      },
      onHover: (event) {
        if (event.kind == PointerDeviceKind.mouse) _pointerOverRows = true;
      },
      onExit: (event) {
        if (event.kind == PointerDeviceKind.mouse) releasePointerHold();
      },
      child: child,
    );
  }
}

class TrackerInfoList extends StatelessWidget {
  final List<TrackerInfo> trackerInfos;
  final String detailTitle;
  final RecordTable<TrackerInfo>? table;
  final ScrollController? controller;
  final bool reverse;
  final bool shrinkWrap;
  final bool groupByMinute;
  final ScrollPhysics? physics;
  final EdgeInsetsGeometry? padding;
  final Widget? Function(TrackerInfo trackerInfo)? actionBuilder;
  final ValueChanged<String>? onExitSelected;

  const TrackerInfoList({
    super.key,
    required this.trackerInfos,
    required this.detailTitle,
    this.table,
    this.controller,
    this.reverse = false,
    this.shrinkWrap = false,
    this.groupByMinute = false,
    this.physics,
    this.padding,
    this.actionBuilder,
    this.onExitSelected,
  });

  bool _showsMinuteAt(int index) {
    if (!groupByMinute) return false;
    final above = index + (reverse ? 1 : -1);
    if (above < 0 || above >= trackerInfos.length) return true;
    int minuteOf(int index) =>
        trackerInfos[index].start.microsecondsSinceEpoch ~/
        Duration.microsecondsPerMinute;
    return minuteOf(index) != minuteOf(above);
  }

  @override
  Widget build(BuildContext context) {
    final baseEstimate = table?.estimateExtent ?? recordListExtentEstimation;
    final today = DateTime.now().show;
    final minuteHeight =
        MediaQuery.textScalerOf(context).scale(AppTextStyle.caption1.leading) +
        _minutePadding.vertical;
    return SuperListView.separated(
      reverse: reverse,
      shrinkWrap: shrinkWrap,
      physics: physics,
      controller: controller,
      padding: padding,
      itemCount: trackerInfos.length,
      extentEstimation: (index, width) =>
          baseEstimate(index, width) +
          (index != null && index.isEven && _showsMinuteAt(index ~/ 2)
              ? minuteHeight
              : 0),
      separatorBuilder: (_, _) => table == null
          ? const SizedBox(height: recordListGap)
          : const SizedBox.shrink(),
      itemBuilder: (_, index) {
        final trackerInfo = trackerInfos[index];
        final row = _buildTrackerInfoItem(
          context,
          trackerInfo,
          isLive: false,
          detailTitle: detailTitle,
          table: table,
          striped: index.isOdd,
          actionBuilder: actionBuilder,
          onExitSelected: onExitSelected,
          compactTime: groupByMinute,
        );
        if (!groupByMinute) return row;
        return Column(
          key: ValueKey(('minute', trackerInfo.id)),
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (_showsMinuteAt(index))
              _MinuteHeading(start: trackerInfo.start, today: today),
            row,
          ],
        );
      },
    );
  }
}

const _minutePadding = EdgeInsets.fromLTRB(16, 8, 16, 4);

class _MinuteHeading extends StatelessWidget {
  final DateTime start;
  final String today;

  const _MinuteHeading({required this.start, required this.today});

  @override
  Widget build(BuildContext context) {
    final stamp = start.showFull;
    final time = stamp.substring(11, 16);
    final label = stamp.startsWith(today)
        ? time
        : '${stamp.substring(5, 10)} $time';
    return Semantics(
      header: true,
      child: Padding(
        padding: _minutePadding,
        child: Text(
          label,
          style: AppTextStyle.caption1
              .of(context, emphasized: true)
              .toTabular
              .copyWith(color: context.colorScheme.onSurfaceVariant),
        ),
      ),
    );
  }
}

/// Same rows as [TrackerInfoList], but diffed by connection id so closed
/// connections collapse out and surviving rows slide to their new slot.
class TrackerInfoAnimatedList extends StatelessWidget {
  final List<TrackerInfo> trackerInfos;
  final String detailTitle;
  final RecordTable<TrackerInfo>? table;
  final ScrollController? controller;
  final EdgeInsetsGeometry? padding;
  final Widget? Function(TrackerInfo trackerInfo)? actionBuilder;
  final ValueChanged<String>? onExitSelected;

  const TrackerInfoAnimatedList({
    super.key,
    required this.trackerInfos,
    required this.detailTitle,
    this.table,
    this.controller,
    this.padding,
    this.actionBuilder,
    this.onExitSelected,
  });

  @override
  Widget build(BuildContext context) {
    final table = this.table;
    final positions = table == null
        ? const <String, int>{}
        : {
            for (final (index, trackerInfo) in trackerInfos.indexed)
              trackerInfo.id: index,
          };
    return KeyedAnimatedList<TrackerInfo>(
      controller: controller,
      padding: padding,
      items: trackerInfos,
      keyOf: (trackerInfo) => trackerInfo.id,
      separator: table == null ? const SizedBox(height: recordListGap) : null,
      itemBuilder: (context, trackerInfo) => _buildTrackerInfoItem(
        context,
        trackerInfo,
        isLive: true,
        detailTitle: detailTitle,
        table: table,
        striped: positions[trackerInfo.id]?.isOdd ?? false,
        actionBuilder: actionBuilder,
        onExitSelected: onExitSelected,
      ),
    );
  }
}

Widget _buildTrackerInfoItem(
  BuildContext context,
  TrackerInfo trackerInfo, {
  required bool isLive,
  required String detailTitle,
  required RecordTable<TrackerInfo>? table,
  required bool striped,
  required Widget? Function(TrackerInfo trackerInfo)? actionBuilder,
  required ValueChanged<String>? onExitSelected,
  bool compactTime = false,
}) {
  if (table != null) {
    return TrackerInfoTableRow(
      key: Key(trackerInfo.id),
      trackerInfo: trackerInfo,
      table: table,
      striped: striped,
      detailTitle: detailTitle,
    );
  }
  return TrackerInfoItem(
    key: Key(trackerInfo.id),
    trackerInfo: trackerInfo,
    isLive: isLive,
    compactTime: compactTime,
    onExitSelected: onExitSelected,
    onClickKeyword: (value) {
      context.commonScaffoldState?.addKeyword(value);
    },
    action: actionBuilder?.call(trackerInfo),
    detailTitle: detailTitle,
  );
}
