import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/common/application_proxy.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/features/form/form.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/ui/icons/icons.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter/foundation.dart' show compute, listEquals;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

typedef ApplicationProxyDraft = ({
  List<ApplicationProxyTarget> targets,
  bool automatic,
});

Future<ApplicationProxyDraft?> showApplicationProxyTargets({
  required BuildContext context,
  required String appKey,
  required String appName,
  required List<ApplicationProxyTarget> targets,
  required bool automatic,
}) {
  return showFormSheet<ApplicationProxyDraft>(
    context: context,
    maxWidth: 780,
    builder: (_) => _ApplicationProxyTargetsForm(
      appKey: appKey,
      appName: appName,
      targets: targets,
      automatic: automatic,
    ),
  );
}

class _ApplicationProxyTargetsForm extends ConsumerStatefulWidget {
  const _ApplicationProxyTargetsForm({
    required this.appKey,
    required this.appName,
    required this.targets,
    required this.automatic,
  });

  final String appKey;
  final String appName;
  final List<ApplicationProxyTarget> targets;
  final bool automatic;

  @override
  ConsumerState<_ApplicationProxyTargetsForm> createState() =>
      _ApplicationProxyTargetsFormState();
}

class _ApplicationProxyTargetsFormState
    extends ConsumerState<_ApplicationProxyTargetsForm>
    with
        WidgetsBindingObserver,
        ActivePollingMixin<_ApplicationProxyTargetsForm> {
  late final _targets = {
    for (final target in widget.targets) target.profileId: target,
  };
  late var _automatic = widget.automatic;
  ProxiesData? _running;

  @override
  Duration get pollInterval => const Duration(seconds: 8);

  @override
  Future<void> poll(PollGuard isCurrent) async {
    if (ref.read(coreStatusProvider) != CoreStatus.connected) return;
    if (_targets.isEmpty && _running != null) return;
    final running = await ref.read(coreHandlerProvider).getProxiesForPreview();
    if (isCurrent()) setState(() => _running = running);
  }

  void _setAutomatic(bool automatic) {
    if (_automatic == automatic) return;
    setState(() {
      _automatic = automatic;
      if (!automatic && _targets.length > 1) {
        final running =
            _running?.proxies[applicationProxyGroupName(widget.appKey)];
        final scoped = ref.read(enabledProfileIdsProvider).length > 1;
        final active = running is Map ? running['activeGroup'] : null;
        final target = _targets.values.firstWhere(
          (target) => _runtimeGroupName(target, scoped) == active,
          orElse: () => _targets.values.first,
        );
        _targets
          ..clear()
          ..[target.profileId] = target;
      }
    });
  }

  Future<void> _pickGroup(int profileId, List<String> groups) async {
    final labels = context.appLocalizations;
    final selected = _targets[profileId]?.group ?? '';
    final group = await showSheet<String>(
      context: context,
      builder: (context) => SelectionSheet<String>(
        title: labels.proxyGroup,
        sections: [
          const SelectionSection(items: ['']),
          SelectionSection(items: groups),
        ],
        labelBuilder: (group) => group.isEmpty ? labels.none : group,
        selectedOf: (_) => selected,
        onSelected: (group) => Navigator.of(context).pop(group),
      ),
    );
    if (!mounted || group == null || group == selected) return;
    setState(() {
      if (group.isEmpty) {
        _targets.remove(profileId);
      } else {
        if (!_automatic) _targets.clear();
        _targets[profileId] = ApplicationProxyTarget(
          profileId: profileId,
          group: group,
        );
      }
    });
  }

  Widget _buildProfile(
    int id,
    Profile? profile, {
    required AsyncValue<_ProfileNodes> config,
  }) {
    final labels = context.appLocalizations;
    final target = _targets[id];
    final names = <String>{
      for (final group in config.value?.groups ?? const <ProxyGroup>[])
        group.name,
    }.toList();
    final status = switch (config) {
      AsyncError(:final error) => userFacingErrorMessage(error, labels),
      _ when config.isLoading => labels.loading,
      _ when target != null && !names.contains(target.group) =>
        labels.applicationProxyGroupUnavailable,
      _ when names.isEmpty => labels.proxyGroupEmpty,
      _ => null,
    };
    return generateSection(
      title: profile?.realLabel ?? '${labels.profile} · $id',
      footer: status,
      items: [
        FormRow(
          title: labels.proxyGroup,
          trailing: Text(target?.group ?? labels.none),
          onPressed: names.isEmpty && target == null
              ? null
              : () => _pickGroup(id, names),
        ),
        if (target != null)
          FormRow(
            title: labels.applicationProxyNodeNameContains,
            trailing: FormRowTextField(
              key: ValueKey((id, target.group)),
              initialValue: target.keyword,
              hintText: labels.optional,
              autocorrect: false,
              inputFormatters: [
                FilteringTextInputFormatter.singleLineFormatter,
                ...TextInputLimits.limit(TextInputLimits.filter),
              ],
              onChanged: (keyword) => setState(() {
                _targets[id] = target.copyWith(keyword: keyword);
              }),
            ),
          ),
      ],
    );
  }

  AsyncValue<_ProfileNodes> _watchConfig(Profile profile) {
    return profile.type == ProfileType.custom
        ? ref
              .watch(setupStateProvider(profile.id))
              .whenData(
                (state) => (
                  groups: state.proxyGroups,
                  proxies: null,
                  customProxies: state.appProxies,
                ),
              )
        : ref
              .watch(clashConfigProvider(profile.id))
              .whenData(
                (config) => (
                  groups: config.proxyGroups,
                  proxies: config.proxies,
                  customProxies: null,
                ),
              );
  }

  @override
  Widget build(BuildContext context) {
    final labels = context.appLocalizations;
    final enabledIds = ref.watch(enabledProfileIdsProvider).toSet();
    final profiles = ref.watch(profilesProvider);
    final ids = {
      for (final profile in profiles)
        if (enabledIds.contains(profile.id) || _targets.containsKey(profile.id))
          profile.id,
      ..._targets.keys,
    };
    final configs = {
      for (final profile in profiles)
        if (enabledIds.contains(profile.id)) profile.id: _watchConfig(profile),
    };
    final draft = [
      for (final target in _targets.values)
        target.copyWith(keyword: target.keyword.trim()),
    ];
    final running = ref.watch(coreStatusProvider) == CoreStatus.connected
        ? _running
        : null;
    return FormPage(
      title: '${widget.appName} · ${labels.proxyGroup}',
      onSave: () => Navigator.of(
        context,
      ).pop<ApplicationProxyDraft>((targets: draft, automatic: _automatic)),
      actions: [
        if (draft.isNotEmpty)
          IconButtonData(
            glyph: AppGlyphs.close,
            tooltip: labels.applicationProxyClearSelection,
            onPressed: () => setState(_targets.clear),
          ),
      ],
      previewSliver: _ApplicationNodePreview(
        draft: draft,
        candidates: [
          for (final target in draft)
            if (configs[target.profileId]?.value case final config?)
              (
                target: target,
                config: config,
                selected:
                    profiles.getProfile(target.profileId)?.selectedMap ??
                    const {},
              ),
        ],
        loading: draft.any(
          (target) => configs[target.profileId]?.isLoading == true,
        ),
        running: running?.proxies,
        routeName: listEquals(draft, widget.targets)
            ? applicationProxyGroupName(widget.appKey)
            : '',
        scoped: enabledIds.length > 1,
        profiles: {
          for (final profile in profiles) profile.id: profile.realLabel,
        },
      ),
      children: [
        if (ids.isEmpty)
          ListFooter(text: labels.applicationProxyNoProfile)
        else ...[
          SegmentedControl<bool>(
            segments: [
              (false, labels.applicationProxyManualSelect),
              (true, labels.applicationProxyAutoSelect),
            ],
            value: _automatic,
            onChanged: _setAutomatic,
          ),
          ListFooter(
            text: _automatic
                ? labels.applicationProxyAutoSelectHint
                : labels.applicationProxyManualSelectHint,
          ),
          for (final id in ids)
            _buildProfile(
              id,
              profiles.getProfile(id),
              config:
                  configs[id] ??
                  const AsyncData((
                    groups: [],
                    proxies: null,
                    customProxies: null,
                  )),
            ),
        ],
      ],
    );
  }
}

typedef _ProfileNodes = ({
  List<ProxyGroup> groups,
  List<Proxy>? proxies,
  List<CustomProxy>? customProxies,
});
typedef _PreviewCandidate = ({
  ApplicationProxyTarget target,
  _ProfileNodes config,
  Map<String, String> selected,
});
typedef _PreviewInput = ({
  List<_PreviewCandidate> candidates,
  Map<String, dynamic>? running,
  String routeName,
  bool scoped,
});
typedef _PreviewResult = ({
  ApplicationProxyTarget target,
  List<String> nodes,
  String? current,
  bool unavailable,
  bool waitingForProviders,
});

String _runtimeGroupName(ApplicationProxyTarget target, bool scoped) => scoped
    ? scopedProfileOutbound(target.profileId, target.group)
    : target.group;

_PreviewResult? _previewNodes(_PreviewInput input) {
  final route = input.running?[input.routeName];
  final active = route is Map ? route['activeGroup'] : null;
  final routeNode = route is Map ? route['now'] : null;
  _PreviewResult? first;
  for (final candidate in input.candidates) {
    final (:target, :config, :selected) = candidate;
    final groups = {for (final group in config.groups) group.name: group};
    if (!groups.containsKey(target.group)) continue;
    final groupName = _runtimeGroupName(target, input.scoped);
    final prefix = input.scoped ? profileOutboundPrefix(target.profileId) : '';
    String displayName(String name) =>
        name.startsWith(prefix) ? name.substring(prefix.length) : name;

    final runtimeGroup = input.running?[groupName];
    final live = runtimeGroup is Map && runtimeGroup['all'] is List;
    final root = live ? groupName : target.group;
    final keyword = target.keyword.toLowerCase();
    final matches = <String>{};
    final visited = <String>{};
    String? marked;
    var waitingForProviders = false;
    String? nextMember(String name, Iterable<String> members) {
      if (live) {
        final proxy = input.running?[name];
        if (proxy case {'now': final String now}) return now;
      }
      final group = groups[name];
      if (group == null || group.type != GroupType.Selector) return null;
      return selected[name] ?? group.defaultSelected ?? members.firstOrNull;
    }

    void visit(String name, {required bool preferred}) {
      if (!visited.add(name)) return;
      final proxy = input.running?[name];
      final group = groups[name];
      if (!live &&
          (group?.use?.isNotEmpty == true ||
              group?.includeAllProviders == true)) {
        waitingForProviders = true;
      }
      final Iterable<String>? members = live
          ? (proxy is Map && proxy['all'] is List
                ? (proxy['all'] as List).whereType<String>()
                : null)
          : (group == null
                ? null
                : [
                    ...?group.proxies,
                    if (group.includeAllProxies == true) ...[
                      if (config.proxies case final proxies?)
                        for (final proxy in proxies) proxy.name,
                      if (config.customProxies case final proxies?)
                        for (final proxy in proxies) proxy.name,
                    ],
                  ]);
      if (members != null) {
        final next = preferred ? nextMember(name, members) : null;
        if (next != null && next != name && members.contains(next)) {
          visit(next, preferred: true);
        }
        for (final member in members) {
          visit(member, preferred: false);
        }
        return;
      }
      if (const {
        'REJECT',
        'REJECT-DROP',
        'PASS',
        'COMPATIBLE',
      }.contains(name)) {
        return;
      }
      final label = displayName(name);
      if (label.toLowerCase().contains(keyword)) {
        matches.add(label);
        if (preferred) marked = label;
      }
    }

    visit(root, preferred: true);
    final result = (
      target: target,
      nodes: matches.toList(),
      current: switch (active) {
        final String name when name == groupName && routeNode is String =>
          matches.contains(displayName(routeNode))
              ? displayName(routeNode)
              : null,
        null when !waitingForProviders =>
          marked ??
              (keyword.isNotEmpty && matches.length == 1
                  ? matches.first
                  : null),
        _ => null,
      },
      unavailable: active == '',
      waitingForProviders: waitingForProviders,
    );
    first ??= result;
    if (groupName == active || (active == null && matches.isNotEmpty)) {
      return result;
    }
  }
  return first;
}

class _ApplicationNodePreview extends StatelessWidget {
  const _ApplicationNodePreview({
    required this.draft,
    required this.candidates,
    required this.loading,
    required this.running,
    required this.routeName,
    required this.scoped,
    required this.profiles,
  });

  final List<ApplicationProxyTarget> draft;
  final List<_PreviewCandidate> candidates;
  final bool loading;
  final Map<String, dynamic>? running;
  final String routeName;
  final bool scoped;
  final Map<int, String> profiles;

  @override
  Widget build(BuildContext context) {
    final input = (
      candidates: candidates,
      running: running,
      routeName: routeName,
      scoped: scoped,
    );
    if ((running?.length ?? 0) > 256 ||
        candidates.any(
          (c) =>
              (c.config.proxies?.length ??
                      c.config.customProxies?.length ??
                      0) >
                  256 ||
              c.config.groups.length > 256 ||
              c.config.groups.any(
                (group) => (group.proxies?.length ?? 0) > 256,
              ),
        )) {
      return FutureBuilder<_PreviewResult?>(
        future: compute(_previewNodes, input),
        builder: (context, snapshot) => _buildNodes(
          context,
          snapshot.data,
          loading: snapshot.connectionState != ConnectionState.done || loading,
        ),
      );
    }
    return _buildNodes(context, _previewNodes(input), loading: loading);
  }

  Widget _buildNodes(
    BuildContext context,
    _PreviewResult? result, {
    required bool loading,
  }) {
    final labels = context.appLocalizations;
    final status = switch (result) {
      _ when draft.isEmpty => labels.applicationProxyFollowRules,
      _ when loading => labels.loading,
      null => labels.applicationProxyGroupUnavailable,
      _ when result.unavailable => labels.applicationProxyGroupUnavailable,
      _ when result.waitingForProviders =>
        labels.applicationProxyProviderNodesAfterStart,
      _ when result.nodes.isEmpty =>
        result.target.keyword.isEmpty
            ? labels.proxyGroupEmpty
            : labels.applicationProxyNoMatchingNodes,
      _ => null,
    };
    return SliverMainAxisGroup(
      slivers: [
        SliverToBoxAdapter(
          child: ListHeader(title: labels.applicationProxyNodePreview),
        ),
        if (result != null)
          SliverToBoxAdapter(
            child: ListFooter(
              text:
                  '${profiles[result.target.profileId] ?? labels.profile} / ${result.target.group}',
            ),
          ),
        if (status != null) SliverToBoxAdapter(child: ListFooter(text: status)),
        if (result != null)
          SliverList.builder(
            itemCount: result.nodes.length,
            itemBuilder: (context, index) {
              final node = result.nodes[index];
              final selected = node == result.current;
              return CommonCard(
                isSelected: selected,
                fillsSelection: true,
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: 9,
                ),
                child: Row(
                  spacing: 8,
                  children: [
                    Expanded(child: Text(node)),
                    if (selected) Text(labels.applicationProxyPreviewSelected),
                  ],
                ),
              );
            },
          ),
      ],
    );
  }
}
