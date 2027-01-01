import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/add_entry/add_contact_form.dart';
import 'package:telepathy/widgets/contacts/add_entry/add_room_form.dart';

Future<void> showAddEntryDialog(BuildContext context) {
  return showTpDialog(
    context: context,
    builder: (BuildContext context) => const AddEntryDialog(),
  );
}

enum _AddEntryView { chooser, contact, room }

class AddEntryDialog extends StatefulWidget {
  const AddEntryDialog({super.key});

  @override
  State<AddEntryDialog> createState() => _AddEntryDialogState();
}

class _AddEntryDialogState extends State<AddEntryDialog> {
  _AddEntryView _view = _AddEntryView.chooser;

  /// Width of the cards and forms inside the dialog's padding.
  static const double _contentWidth = 340;

  @override
  Widget build(BuildContext context) {
    final Widget body = switch (_view) {
      _AddEntryView.chooser => _Chooser(
          onContact: () => setState(() => _view = _AddEntryView.contact),
          onRoom: () => setState(() => _view = _AddEntryView.room),
        ),
      _AddEntryView.contact => const AddContactForm(),
      _AddEntryView.room => const AddRoomForm(),
    };
    final String title = switch (_view) {
      _AddEntryView.chooser => 'Add New',
      _AddEntryView.contact => 'Add Contact',
      _AddEntryView.room => 'Add Room',
    };

    return TpDialog(
      width: _contentWidth + 2 * context.tp.space.xxl,
      semanticLabel: title,
      title: _DialogHeader(
        title: title,
        onBack: _view == _AddEntryView.chooser
            ? null
            : () => setState(() => _view = _AddEntryView.chooser),
      ),
      content: body,
    );
  }
}

class _DialogHeader extends StatelessWidget {
  final String title;
  final VoidCallback? onBack;

  const _DialogHeader({required this.title, this.onBack});

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        if (onBack != null) ...[
          SizedBox.square(
            dimension: 32,
            child: TpIconButton(
              onPressed: onBack,
              padding: EdgeInsets.zero,
              constraints: const BoxConstraints.tightFor(width: 32, height: 32),
              icon: const TpIcon(TpIcons.back, size: 22),
              tooltip: 'Back',
            ),
          ),
          const SizedBox(width: 8),
        ],
        Text(title),
      ],
    );
  }
}

class _Chooser extends StatelessWidget {
  final VoidCallback onContact;
  final VoidCallback onRoom;

  const _Chooser({required this.onContact, required this.onRoom});

  @override
  Widget build(BuildContext context) {
    // Both cards take the height of the taller one, so enlarged text grows
    // them alike.
    return IntrinsicHeight(
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            child: _OptionCard(
              icon: TpIcons.profile,
              title: 'Contact',
              description: 'Call one person directly',
              onTap: onContact,
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: _OptionCard(
              icon: TpIcons.group,
              title: 'Room',
              description: 'Group call with several peers',
              onTap: onRoom,
            ),
          ),
        ],
      ),
    );
  }
}

class _OptionCard extends StatelessWidget {
  final String icon;
  final String title;
  final String description;
  final VoidCallback onTap;

  const _OptionCard({
    required this.icon,
    required this.title,
    required this.description,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final colors = theme.colors;
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);
    final Duration duration = theme.motion.scaled(theme.motion.fast,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);

    return TpPressable.builder(
      onPressed: onTap,
      borderRadius: radius,
      builder: (BuildContext context, Set<WidgetState> states, _) =>
          AnimatedContainer(
        duration: duration,
        // 164 px at the default text size; taller when the text needs it.
        constraints: const BoxConstraints(minHeight: 164),
        padding: const EdgeInsets.symmetric(vertical: 20, horizontal: 12),
        decoration: BoxDecoration(
          color: colors.bgRaised,
          borderRadius: radius,
          border: Border.all(
            color: states.contains(WidgetState.hovered)
                ? colors.accent
                : colors.borderDefault,
            width: 1.5,
          ),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            TpAvatar(radius: 22, child: TpIcon(icon, size: 26)),
            const SizedBox(height: 12),
            Text(title, style: theme.type.large),
            const SizedBox(height: 4),
            Text(
              description,
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 12, color: colors.textMuted),
            ),
          ],
        ),
      ),
    );
  }
}
