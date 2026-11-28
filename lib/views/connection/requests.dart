import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/core/controller.dart';
import 'package:fl_clash/core/method.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/features/features.dart';
import 'package:fl_clash/models/connection_filter.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/state.dart';
import 'package:fl_clash/ui/icons/icons.dart';
import 'package:fl_clash/views/dns_queries.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter/foundation.dart' show compute;
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

part 'connections.dart';
part 'requests_filters.dart';

class RequestsView extends ConsumerStatefulWidget {
  final RequestFeed? initialFeed;
  final Future<List<TrackerInfo>> Function()? connectionsReader;

  const RequestsView({
    super.key,
    this.initialFeed,
    @visibleForTesting this.connectionsReader,
  });

  @override
  ConsumerState<RequestsView> createState() => _RequestsViewState();
}

class _RequestsViewState extends ConsumerState<RequestsView> {
  final _recent = TrackerInfoListController();
  final _live = TrackerInfoListController();
  final _filters = ConnectionFilters();
  final _liveKey = GlobalKey<_LiveConnectionsState>();
  var _status = ConnectionStatus.all;
  var _showDns = false;
  late var _feed =
      widget.initialFeed ??
      (ref.read(currentPageLabelProvider) == PageLabel.connections
          ? RequestFeed.live
          : ref.read(appSettingProvider).requestFeed);

  void _selectFeed(RequestFeed feed) {
    if (feed == _feed) {
      return;
    }
    setState(() => _feed = feed);
    if (widget.initialFeed == null) {
      ref
          .read(appSettingProvider.notifier)
          .update((state) => state.copyWith(requestFeed: feed));
    }
  }

  TrackerInfoListController get _visibleFeed =>
      _feed == RequestFeed.recent ? _recent : _live;

  void _toggleExit(String exit) {
    _visibleFeed.releasePointerHold();
    _filters.toggleExit(exit);
  }

  Widget _buildFilters(BuildContext context) {
    final labels = context.appLocalizations;
    return ListenableBuilder(
      listenable: _filters,
      builder: (context, _) => CommonPopupBox(
        targetBuilder: (open) => AppBarActionButton(
          data: IconButtonData(
            glyph: AppGlyphs.filter,
            tooltip: labels.filters,
            isSelected: _filters.isNotEmpty,
            onPressed: open,
          ),
        ),
        popupBuilder: (_) => CommonPopupMenu(
          items: [
            for (final field in ConnectionFilterField.values)
              CommonPopupMenuItem(
                label: _filterLabel(context, field),
                checked: _filters.selectedOf(field).isEmpty ? null : true,
                onPressed: () => showInSheet<void>(
                  context,
                  builder: (_) => _RequestFilterChoices(
                    field: field,
                    requests: _visibleFeed.value.trackerInfos,
                    filters: _filters,
                  ),
                ),
              ),
            if (_filters.isNotEmpty)
              CommonPopupMenuItem(
                label: labels.reset,
                section: const CommonPopupMenuSection(),
                onPressed: _filters.clear,
              ),
          ],
        ),
      ),
    );
  }

  @override
  void dispose() {
    _recent.dispose();
    _live.dispose();
    _filters.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final localizations = context.appLocalizations;
    if (_showDns) {
      return DnsQueriesView(
        onShowRequests: () => setState(() => _showDns = false),
      );
    }
    String labelOf(RequestFeed feed) => switch (feed) {
      RequestFeed.recent => localizations.recentRequests,
      RequestFeed.live => localizations.liveConnections,
    };
    final counts = _feed == RequestFeed.recent
        ? ref.watch(
            requestsProvider.select(
              (log) => (
                all: log.count(ConnectionStatus.all),
                active: log.count(ConnectionStatus.active),
                closed: log.count(ConnectionStatus.closed),
                failed: log.count(ConnectionStatus.failed),
              ),
            ),
          )
        : null;
    return CommonScaffold(
      title: labelOf(_feed),
      titleMenuItems: [
        for (final feed in RequestFeed.values)
          CommonPopupMenuItem(
            label: labelOf(feed),
            checked: feed == _feed,
            onPressed: () => _selectFeed(feed),
          ),
        CommonPopupMenuItem(
          label: localizations.dnsQueries,
          onPressed: () => setState(() => _showDns = true),
        ),
        if (counts != null)
          CommonPopupMenuItem(
            label: localizations.status,
            subtitle: connectionStatusLabel(context, _status),
            subItems: [
              for (final (status, count) in [
                (ConnectionStatus.all, counts.all),
                (ConnectionStatus.active, counts.active),
                (ConnectionStatus.closed, counts.closed),
                (ConnectionStatus.failed, counts.failed),
              ])
                CommonPopupMenuItem(
                  label: '${connectionStatusLabel(context, status)} ($count)',
                  checked: _status == status,
                  onPressed: () => setState(() => _status = status),
                ),
            ],
          ),
      ],
      searchState: AppBarSearchState(
        onSearch: (query) {
          _recent.search(query);
          _live.search(query);
        },
      ),
      onKeywordsUpdate: (keywords) {
        _recent.updateKeywords(keywords);
        _live.updateKeywords(keywords);
      },
      actions: [_buildFilters(context)],
      iconActions: [
        if (_feed == RequestFeed.live)
          IconButtonData(
            glyph: AppGlyphs.clearAll,
            tooltip: localizations.closeConnections,
            onPressed: () => _liveKey.currentState?.closeAll(),
          ),
      ],
      body: switch (_feed) {
        RequestFeed.recent => _RecentRequests(
          listController: _recent,
          status: _status,
          filters: _filters,
          onExitSelected: _toggleExit,
        ),
        RequestFeed.live => _LiveConnections(
          key: _liveKey,
          listController: _live,
          connectionsReader: widget.connectionsReader,
          filters: _filters,
          onExitSelected: _toggleExit,
        ),
      },
    );
  }
}

class _RecentRequests extends ConsumerStatefulWidget {
  const _RecentRequests({
    required this.listController,
    required this.status,
    required this.filters,
    required this.onExitSelected,
  });

  final TrackerInfoListController listController;
  final ConnectionStatus status;
  final ConnectionFilters filters;
  final ValueChanged<String> onExitSelected;

  @override
  ConsumerState<_RecentRequests> createState() => _RecentRequestsState();
}

class _RecentRequestsState extends ConsumerState<_RecentRequests>
    with
        WidgetsBindingObserver,
        ActivePollingMixin<_RecentRequests>,
        RouteMotionHoldMixin<_RecentRequests> {
  final _throttler = Throttler();
  TrackerInfoListController get _listController => widget.listController;
  late final ScrollController _scrollController;
  late final _physics = FollowEndScrollPhysics(
    isFollowing: () => _listController.value.autoScrollToEnd,
  );

  @override
  void initState() {
    super.initState();
    _scrollController = sheetScrollController(
      context,
      initialScrollOffset: double.maxFinite,
    );
    _listController.resumeAutoScrollToEnd(ref.read(requestsProvider).list);
    ref.listenManual(requestsProvider.select((state) => state.revision), (
      _,
      _,
    ) {
      _throttleRequestsUpdate();
    });
    ref.listenManual(coreStatusProvider, (_, _) => restartPolling());
  }

  @override
  Duration get pollInterval => const Duration(seconds: 1);

  @override
  bool get canPoll =>
      super.canPoll && ref.read(coreStatusProvider) == CoreStatus.connected;

  @override
  Future<void> poll(PollGuard isCurrent) async {
    final lineage = ref.read(requestsProvider).lineage;
    final requestedAt = DateTime.now();
    final core = ref.read(coreHandlerProvider);
    try {
      final active = await core.getConnections(rememberApplications: false);
      if (isCurrent()) {
        ref.read(requestsProvider.notifier).sync(active, requestedAt, lineage);
      }
    } catch (error) {
      commonPrint.log(
        'requests connections error: $error',
        logLevel: coreFailureLogLevel(error),
      );
    }
  }

  @override
  void dispose() {
    _throttler.cancel(FunctionTag.requests);
    _listController.releasePointerHold(discard: true);
    _scrollController.dispose();
    super.dispose();
  }

  void _throttleRequestsUpdate() {
    _throttler.call(FunctionTag.requests, () {
      if (!mounted) {
        return;
      }
      updateWhenRouteSettled(
        () => _listController.setTrackerInfos(ref.read(requestsProvider).list),
      );
    }, duration: renderThrottleDuration);
  }

  @override
  Widget build(BuildContext context) {
    final appLocalizations = context.appLocalizations;
    return ListenableBuilder(
      listenable: Listenable.merge([_listController, widget.filters]),
      builder: (context, _) {
        final state = _listController.value;
        final requests = widget.filters.apply(
          state.list,
          status: widget.status,
        );
        return NullStatusSwitcher(
          isEmpty: requests.isEmpty,
          isSearching: state.isSearching || widget.filters.isNotEmpty,
          nullStatus: NullStatus(
            label: appLocalizations.nullTip(appLocalizations.requests),
            illustration: NullStatusIllustration.requests,
          ),
          child: RecordTableFrame<TrackerInfo>(
            tableId: 'requests',
            items: requests,
            keepSort: true,
            reverse: true,
            columnsOf: (width) => trackerInfoColumns(
              context,
              width: width,
              isLive: false,
              onExitSelected: widget.onExitSelected,
            ),
            builder: (context, table, ordered) => Align(
              alignment: Alignment.topCenter,
              child: FloatingScrollbar(
                controller: _scrollController,
                hintBuilder: (fraction) {
                  final index = (fraction * (ordered.length - 1)).round();
                  return ordered[index].start.showFull;
                },
                child: ScrollToEndBox(
                  controller: _scrollController,
                  enable: state.autoScrollToEnd,
                  onCancelToEnd: () {
                    _listController.setAutoScrollToEnd(false);
                  },
                  onResumeToEnd: () {
                    _listController.resumeAutoScrollToEnd(
                      ref.read(requestsProvider).list,
                    );
                  },
                  child: _listController.holdRowsOnHover(
                    TrackerInfoList(
                      reverse: true,
                      shrinkWrap: true,
                      groupByMinute: identical(ordered, requests),
                      physics: _physics,
                      controller: _scrollController,
                      padding: EdgeInsets.only(
                        top: context.contentTopPadding,
                        bottom: 16 + context.bottomInset,
                      ),
                      trackerInfos: ordered,
                      table: table,
                      onExitSelected: widget.onExitSelected,
                      detailTitle: appLocalizations.details(
                        appLocalizations.request,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
