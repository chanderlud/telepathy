import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/widgets/contacts/add_entry_dialog.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';
import 'package:telepathy/widgets/contacts/snap_scroll_physics.dart';
import 'package:telepathy/ui/ui.dart';

const double managerStatusSize = 28;
const double contactsHeaderHeight = 36;
const double addButtonSize = 36;
const double addIconSize = 28;

/// List-viewport height at which 3 contact rows fit comfortably
/// (~53px each, matching the narrow non-compact layout). Below this the
/// list shows 2 rows instead.
const double minThreeItemListHeight = 160;

/// A widget which displays a list of ContactWidgets.
class ContactsList extends StatelessWidget {
  final List<Contact> contacts;
  final List<Room> rooms;

  const ContactsList({super.key, required this.contacts, required this.rooms});

  @override
  Widget build(BuildContext context) {
    final stateController = context.watch<StateController>();
    final telepathy = context.read<Telepathy>();
    final ManagerState managerState = stateController.sessionManagerState;
    final bool isCompact = context.isCompactContacts || context.isCompactWide;
    final List<Object> items = [
      // Rooms lead the list: there are usually few of them, and below a
      // long contact list they would never scroll into view.
      ...rooms,
      ...contacts,
    ];

    return Container(
      padding: EdgeInsets.only(
        bottom: isCompact ? 8 : 15,
        left: 12,
        right: 12,
        top: isCompact ? 2 : 8,
      ),
      decoration: BoxDecoration(
        color: context.tp.colors.bgPanel,
        borderRadius: BorderRadius.circular(10.0),
      ),
      child: Column(
        mainAxisAlignment: MainAxisAlignment.spaceBetween,
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          LayoutBuilder(builder: (context, headerConstraints) {
            // Width budget for the header. When the card is too narrow for
            // the full "Session Manager" label plus the status icon (and the
            // restart button in the failed state), drop the label and keep
            // the icons — otherwise the row overflows (issue #58, case 1).
            const double contactsTitleWidth = 126;
            const double statusIconWidth = 44; // gap + icon + chip padding
            const double restartButtonWidth = 38;
            final double labelBudget = headerConstraints.maxWidth -
                contactsTitleWidth -
                statusIconWidth -
                (managerState == ManagerState.failed ? restartButtonWidth : 0);
            final bool showManagerLabel = labelBudget >= 110;

            return Padding(
                padding: EdgeInsets.symmetric(
                  horizontal: 8,
                  vertical: isCompact ? 0 : 7,
                ),
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    ConstrainedBox(
                      // A minimum, so the heading keeps its height with
                      // enlarged text.
                      constraints: const BoxConstraints(
                        minHeight: contactsHeaderHeight,
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.center,
                        children: [
                          Text(
                            'Contacts',
                            style: context.tp.type.heading,
                          ),
                          const SizedBox(width: 10),
                          SizedBox.square(
                            dimension: addButtonSize,
                            child: TpIconButton(
                              onPressed: () => showAddEntryDialog(context),
                              semanticLabel: 'Add contact or room',
                              constraints: const BoxConstraints.tightFor(
                                width: addButtonSize,
                                height: addButtonSize,
                              ),
                              padding: EdgeInsets.zero,
                              icon:
                                  const TpIcon(TpIcons.plus, size: addIconSize),
                            ),
                          ),
                        ],
                      ),
                    ),
                    Flexible(
                      fit: FlexFit.loose,
                      child: Transform.translate(
                        offset: Offset(0, isCompact ? 0 : 1.5),
                        child: Container(
                          height: 34,
                          decoration: BoxDecoration(
                            color: context.tp.colors.bgRaised,
                            borderRadius: BorderRadius.circular(10),
                          ),
                          padding: EdgeInsets.only(
                              left: showManagerLabel ? 8 : 3, right: 3),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.center,
                            children: [
                              if (showManagerLabel)
                                Flexible(
                                  fit: FlexFit.loose,
                                  child: Text(
                                    'Session Manager',
                                    style: context.tp.type.strong,
                                    overflow: TextOverflow.ellipsis,
                                    maxLines: 1,
                                  ),
                                ),
                              if (showManagerLabel) const SizedBox(width: 5),
                              managerStatusIcon(context, managerState),
                              if (managerState == ManagerState.failed) ...[
                                const SizedBox(width: 10),
                                SizedBox.square(
                                  dimension: 28,
                                  child: TpIconButton(
                                    onPressed: () {
                                      telepathy.restartManager();
                                    },
                                    constraints: const BoxConstraints.tightFor(
                                      width: 28,
                                      height: 28,
                                    ),
                                    padding: EdgeInsets.zero,
                                    icon: TpIcon(
                                      TpIcons.restart,
                                      color: context.tp.colors.danger,
                                      semanticLabel: 'Restart session manager',
                                    ),
                                  ),
                                ),
                              ],
                            ],
                          ),
                        ),
                      ),
                    )
                  ],
                ));
          }),
          SizedBox(height: isCompact ? 2.5 : 10),
          Flexible(
            fit: FlexFit.loose,
            child: Container(
              decoration: BoxDecoration(
                color: context.tp.colors.bgRaised,
                borderRadius: BorderRadius.circular(10),
              ),
              padding: const EdgeInsets.symmetric(vertical: 3),
              child: LayoutBuilder(builder: (context, constraints) {
                // The viewport always fits a whole number of items: 3 when
                // the height allows comfortable rows, otherwise 2. Driving
                // this from the measured height (not the compact flag)
                // keeps the wide compact layout — whose taller cap fits 3 —
                // from stretching 2 fat items to fill the space.
                final itemHeight = constraints.maxHeight /
                    (constraints.maxHeight >= minThreeItemListHeight ? 3 : 2);

                return ListView.builder(
                  itemCount: items.length,
                  itemExtent: itemHeight, // every item = 1/3 of viewport
                  physics: SnapScrollPhysics(itemExtent: itemHeight),
                  itemBuilder: (BuildContext context, int index) {
                    final item = items[index];

                    // Stable `ValueKey` per identity pins the widget
                    // State to the contact/room across rebuilds, so an
                    // in-flight `startCall`/`joinRoom` continuation is
                    // not observed by a swapped-in sibling.
                    if (item is Contact) {
                      return ContactWidget(
                        key: ValueKey<String>('contact:${item.id()}'),
                        contact: item,
                      );
                    } else if (item is Room) {
                      return RoomWidget(
                        key: ValueKey<String>('room:${item.id}'),
                        room: item,
                      );
                    } else {
                      return const SizedBox.shrink();
                    }
                  },
                );
              }),
            ),
          ),
        ],
      ),
    );
  }
}

Widget managerStatusIcon(BuildContext context, ManagerState managerState) {
  final colors = context.tp.colors;

  return SizedBox.square(
    dimension: managerStatusSize,
    child: Center(
      child: switch (managerState) {
        ManagerState.active => TpIcon(
            TpIcons.shieldYes,
            semanticLabel: 'Manager active icon',
            color: colors.accent,
            size: managerStatusSize,
          ),
        ManagerState.starting => const TpSpinner(
            size: 18,
            strokeWidth: 3,
            semanticLabel: 'Session manager starting',
          ),
        ManagerState.failed || ManagerState.stopped => TpIcon(
            TpIcons.shieldOff,
            semanticLabel: 'Manager inactive icon',
            color: colors.danger,
            size: managerStatusSize,
          ),
      },
    ),
  );
}
