part of 'requests.dart';

String _filterLabel(BuildContext context, ConnectionFilterField field) {
  final labels = context.appLocalizations;
  return switch (field) {
    ConnectionFilterField.app => labels.app,
    ConnectionFilterField.exit => labels.outboundExit,
    ConnectionFilterField.rule => labels.rule,
    ConnectionFilterField.protocol => labels.protocol,
  };
}

class _RequestFilterChoices extends StatefulWidget {
  final ConnectionFilterField field;
  final List<TrackerInfo> requests;
  final ConnectionFilters filters;

  const _RequestFilterChoices({
    required this.field,
    required this.requests,
    required this.filters,
  });

  @override
  State<_RequestFilterChoices> createState() => _RequestFilterChoicesState();
}

class _RequestFilterChoicesState extends State<_RequestFilterChoices> {
  late final _options = compute(connectionFilterOptions, (
    field: widget.field,
    items: widget.requests,
    selected: widget.filters.selectedOf(widget.field).toList(),
  ));
  var _query = SearchQuery('');

  @override
  Widget build(BuildContext context) {
    final label = _filterLabel(context, widget.field);
    return CommonScaffold(
      title: label,
      searchState: AppBarSearchState(
        onSearch: (query) => setState(() => _query = SearchQuery(query)),
      ),
      body: FutureBuilder<List<ConnectionFilterOption>>(
        future: _options,
        builder: (context, snapshot) {
          final options = (snapshot.data ?? const <ConnectionFilterOption>[])
              .whereMatches(_query, (option) => [option.label, option.path])
              .toList();
          return NullStatusSwitcher(
            isLoading: snapshot.connectionState != ConnectionState.done,
            isEmpty: options.isEmpty,
            isSearching: _query.isNotEmpty,
            nullStatus: NullStatus(
              label: context.appLocalizations.nullTip(label),
            ),
            child: ListenableBuilder(
              listenable: widget.filters,
              builder: (context, _) => ListView.builder(
                padding: EdgeInsets.fromLTRB(
                  16,
                  context.sectionsTopPadding,
                  16,
                  20 + context.bottomInset,
                ),
                itemCount: options.length,
                itemBuilder: (context, index) {
                  final option = options[index];
                  final path = option.path;
                  final selected = widget.filters.contains(
                    widget.field,
                    option.value,
                  );
                  return ItemPositionProvider(
                    position: ItemPosition.get(index, options.length),
                    child: DecorationListItem(
                      title: TooltipText(
                        text: Text(
                          option.label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      subtitle: path == null ? null : TooltipLabel(path),
                      isSelected: selected,
                      trailing: selected ? const SelectionCheck() : null,
                      onPressed: () =>
                          widget.filters.toggle(widget.field, option),
                    ),
                  );
                },
              ),
            ),
          );
        },
      ),
    );
  }
}
