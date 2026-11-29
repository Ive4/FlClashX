import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/common/application_proxy.dart';
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/features/form/form.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/providers.dart';
import 'package:fl_clash/widgets/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

Future<List<ApplicationProxyTarget>?> showApplicationProxyTargets({
  required BuildContext context,
  required String appKey,
  required String appName,
  required List<ApplicationProxyTarget> targets,
}) {
  return showFormSheet<List<ApplicationProxyTarget>>(
    context: context,
    builder: (_) => _ApplicationProxyTargetsForm(
      appKey: appKey,
      appName: appName,
      targets: targets,
    ),
  );
}

class _ApplicationProxyTargetsForm extends ConsumerStatefulWidget {
  const _ApplicationProxyTargetsForm({
    required this.appKey,
    required this.appName,
    required this.targets,
  });

  final String appKey;
  final String appName;
  final List<ApplicationProxyTarget> targets;

  @override
  ConsumerState<_ApplicationProxyTargetsForm> createState() =>
      _ApplicationProxyTargetsFormState();
}

class _ApplicationProxyTargetsFormState
    extends ConsumerState<_ApplicationProxyTargetsForm> {
  late final _savedTargets = {
    for (final target in widget.targets) target.profileId: target,
  };
  late final _targets = {..._savedTargets};
  late final _routeStatus =
      _targets.isEmpty || ref.read(coreStatusProvider) != CoreStatus.connected
      ? null
      : ref
            .read(coreHandlerProvider)
            .getApplicationRouteStatus(
              applicationProxyGroupName(widget.appKey),
            );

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
        labelBuilder: (group) =>
            group.isEmpty ? labels.applicationProxyFollowRules : group,
        selectedOf: (_) => selected,
        onSelected: (group) => Navigator.of(context).pop(group),
      ),
    );
    if (!mounted || group == null || group == selected) return;
    setState(() {
      if (group.isEmpty) {
        _targets.remove(profileId);
      } else {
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
    required AsyncValue<List<ProxyGroup>> groups,
    required bool scoped,
    required Map<String, String> routeStatus,
  }) {
    final labels = context.appLocalizations;
    final target = _targets[id];
    final names = <String>{
      for (final group in groups.value ?? const <ProxyGroup>[]) group.name,
    }.toList();
    final saved = _savedTargets[id];
    final reason =
        target != null &&
            saved?.group == target.group &&
            saved?.keyword == target.keyword.trim()
        ? routeStatus[scoped
              ? scopedProfileOutbound(id, target.group)
              : target.group]
        : null;
    final status = switch (groups) {
      AsyncError(:final error) => userFacingErrorMessage(error, labels),
      _ when groups.isLoading => labels.loading,
      _ when target != null && !names.contains(target.group) =>
        labels.applicationProxyGroupUnavailable,
      _ when reason == 'no-match' => labels.applicationProxyNoMatchingNodes,
      _ when reason == 'unavailable' => labels.applicationProxyGroupUnavailable,
      _ when names.isEmpty => labels.proxyGroupEmpty,
      _ => null,
    };
    return generateSection(
      title: profile?.realLabel ?? '${labels.profile} · $id',
      footer: status,
      items: [
        FormRow(
          title: labels.proxyGroup,
          trailing: Text(target?.group ?? labels.applicationProxyFollowRules),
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

  AsyncValue<List<ProxyGroup>> _watchGroups(Profile profile) {
    return profile.type == ProfileType.custom
        ? ref
              .watch(setupStateProvider(profile.id))
              .whenData((state) => state.proxyGroups)
        : ref
              .watch(clashConfigProvider(profile.id))
              .whenData((config) => config.proxyGroups);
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
    final groupsByProfile = {
      for (final profile in profiles)
        if (enabledIds.contains(profile.id)) profile.id: _watchGroups(profile),
    };
    return FutureBuilder<Map<String, String>>(
      future: _routeStatus,
      builder: (context, snapshot) => FormPage(
        title: '${widget.appName} · ${labels.proxyGroup}',
        onSave: () => Navigator.of(context).pop<List<ApplicationProxyTarget>>([
          for (final id in ids)
            if (_targets[id] case final target?)
              target.copyWith(keyword: target.keyword.trim()),
        ]),
        children: [
          if (ids.isEmpty) ListFooter(text: labels.applicationProxyNoProfile),
          for (final id in ids)
            _buildProfile(
              id,
              profiles.getProfile(id),
              groups: groupsByProfile[id] ?? const AsyncData([]),
              scoped: enabledIds.length > 1,
              routeStatus: snapshot.data ?? const {},
            ),
        ],
      ),
    );
  }
}
