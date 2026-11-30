import 'package:fl_clash/common/common.dart';
import 'package:fl_clash/ui/icons/icons.dart';
import 'package:fl_clash/ui/ui.dart';
import 'package:material_ui/material_ui.dart';

import 'custom_issue.dart';

/// A form [showFormSheet] opens: grouped rows under a bar whose check saves,
/// with why the last save was refused above them.
class FormPage extends StatelessWidget {
  final String title;
  final VoidCallback onSave;
  final String? saveLabel;
  final List<IconButtonData> actions;
  final String? error;
  final bool saving;
  final List<Widget> children;
  final Widget? previewSliver;

  const FormPage({
    super.key,
    required this.title,
    required this.onSave,
    this.saveLabel,
    this.actions = const [],
    this.error,
    this.saving = false,
    required this.children,
    this.previewSliver,
  });

  @override
  Widget build(BuildContext context) {
    final items = [ErrorBanner(message: error), ...children];
    final padding = EdgeInsets.fromLTRB(
      16,
      context.sectionsTopPadding,
      16,
      20 + context.bottomInset,
    );
    final preview = previewSliver;
    return CommonScaffold(
      title: title,
      iconActions: actions,
      confirmationAction: IconButtonData(
        glyph: AppGlyphs.check,
        tooltip: saveLabel ?? context.appLocalizations.save,
        isLoading: saving,
        onPressed: saving ? null : onSave,
      ),
      body: preview == null
          ? ListView(shrinkWrap: true, padding: padding, children: items)
          : LayoutBuilder(
              builder: (context, constraints) {
                final form = SliverList.list(children: items);
                if (constraints.maxWidth < 640 ||
                    SheetScrollScope.of(context) != null) {
                  return CustomScrollView(
                    shrinkWrap: true,
                    slivers: [
                      SliverPadding(
                        padding: padding,
                        sliver: SliverMainAxisGroup(slivers: [form, preview]),
                      ),
                    ],
                  );
                }
                return PrimaryScrollController.none(
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Expanded(
                        flex: 3,
                        child: CustomScrollView(
                          shrinkWrap: true,
                          slivers: [
                            SliverPadding(padding: padding, sliver: form),
                          ],
                        ),
                      ),
                      Expanded(
                        flex: 2,
                        child: CustomScrollView(
                          shrinkWrap: true,
                          slivers: [
                            SliverPadding(
                              padding: padding.copyWith(left: 0),
                              sliver: preview,
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                );
              },
            ),
    );
  }
}
