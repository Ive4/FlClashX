part of 'requests.dart';

class _LiveConnections extends ConsumerStatefulWidget {
  final TrackerInfoListController listController;
  final Future<List<TrackerInfo>> Function()? connectionsReader;
  final ConnectionFilters filters;
  final ValueChanged<String> onExitSelected;

  const _LiveConnections({
    super.key,
    required this.listController,
    required this.connectionsReader,
    required this.filters,
    required this.onExitSelected,
  });

  @override
  ConsumerState<_LiveConnections> createState() => _LiveConnectionsState();
}

class _LiveConnectionsState extends ConsumerState<_LiveConnections>
    with
        WidgetsBindingObserver,
        ActivePollingMixin<_LiveConnections>,
        RouteMotionHoldMixin<_LiveConnections> {
  CoreController get _core => ref.read(coreHandlerProvider);

  var _ranking = TrackerRanking.empty;
  late final ScrollController _scrollController;
  var _loaded = false;

  @override
  void initState() {
    super.initState();
    _scrollController = sheetScrollController(context);
  }

  @override
  Duration get pollInterval => const Duration(seconds: 1);

  Future<void> closeAll() => _close(_core.closeConnections);

  @override
  Future<void> poll(PollGuard isCurrent) async {
    final lineage = ref.read(requestsProvider).lineage;
    final requestedAt = DateTime.now();
    final ranked = await _readConnections();
    if (!isCurrent()) {
      return;
    }
    if (ranked != null) {
      _ranking = ranked.ranking;
      if (ref.read(coreStatusProvider) == CoreStatus.connected) {
        ref
            .read(requestsProvider.notifier)
            .sync(ranked.trackerInfos, requestedAt, lineage);
      }
    }
    _showConnections(ranked?.trackerInfos);
  }

  Future<RankedTrackerInfos?> _readConnections() async {
    final rank = rankAfter(_ranking);
    try {
      final connectionsReader = widget.connectionsReader;
      return connectionsReader != null
          ? rank(await connectionsReader())
          : await _core.getConnectionsWith(rank);
    } catch (error) {
      commonPrint.log(
        'updateConnections error: $error',
        logLevel: coreFailureLogLevel(error),
      );
      return null;
    }
  }

  void _showConnections(List<TrackerInfo>? trackerInfos) {
    if (!_loaded) {
      setState(() => _loaded = true);
      widget.listController.setTrackerInfos(trackerInfos ?? const []);
      return;
    }
    if (trackerInfos != null) {
      updateWhenRouteSettled(
        () => widget.listController.setTrackerInfos(trackerInfos),
      );
    }
  }

  Future<void> _close(Future<void> Function() close) async {
    await globalState.safeRun(close);
    if (mounted) {
      widget.listController.releasePointerHold();
      restartPolling();
    }
  }

  @override
  void dispose() {
    widget.listController.releasePointerHold(discard: true);
    _scrollController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final appLocalizations = context.appLocalizations;
    return ListenableBuilder(
      listenable: Listenable.merge([widget.listController, widget.filters]),
      builder: (context, _) {
        final state = widget.listController.value;
        final connections = widget.filters.apply(state.list);
        Widget buildAction(TrackerInfo trackerInfo) {
          return _BlockConnectionButton(
            onPressed: () =>
                _close(() => _core.closeConnection(trackerInfo.id)),
          );
        }

        return NullStatusSwitcher(
          isLoading: !_loaded,
          isEmpty: connections.isEmpty,
          isSearching: state.isSearching || widget.filters.isNotEmpty,
          nullStatus: NullStatus(
            label: appLocalizations.nullTip(appLocalizations.connections),
            illustration: NullStatusIllustration.connections,
          ),
          child: RecordTableFrame<TrackerInfo>(
            tableId: 'connections',
            items: connections,
            keepSort: true,
            columnsOf: (width) => trackerInfoColumns(
              context,
              width: width,
              isLive: true,
              actionBuilder: buildAction,
              onExitSelected: widget.onExitSelected,
            ),
            builder: (context, table, connections) =>
                widget.listController.holdRowsOnHover(
                  TrackerInfoAnimatedList(
                    controller: _scrollController,
                    padding: EdgeInsets.only(
                      top: context.contentTopPadding,
                      bottom: 16 + context.bottomInset,
                    ),
                    trackerInfos: connections,
                    table: table,
                    detailTitle: appLocalizations.details(
                      appLocalizations.connection,
                    ),
                    actionBuilder: buildAction,
                    onExitSelected: widget.onExitSelected,
                  ),
                ),
          ),
        );
      },
    );
  }
}

// One per live row: an IconButton would add a theme animation to each.
class _BlockConnectionButton extends StatelessWidget {
  final VoidCallback onPressed;

  const _BlockConnectionButton({required this.onPressed});

  @override
  Widget build(BuildContext context) {
    return Tooltip(
      message: context.appLocalizations.blockConnection,
      child: Semantics(
        button: true,
        child: InkWell(
          onTap: onPressed,
          customBorder: AppShape.circle,
          child: SizedBox.square(
            dimension: 28,
            child: Center(
              child: GlyphIcon(
                AppGlyphs.block,
                size: 16,
                color: context.colorScheme.onSurfaceVariant,
              ),
            ),
          ),
        ),
      ),
    );
  }
}
