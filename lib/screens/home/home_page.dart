// TODO(text-components): remove once TpTextField/TpSelect land. The page
// still hosts Material text fields (chat input) that need a Material
// ancestor.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' show Material, MaterialType;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/constants/app_constants.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/widgets/call/call.dart';
import 'package:telepathy/widgets/chat/chat.dart';
import 'package:telepathy/widgets/contacts/contacts.dart';
import 'package:telepathy/widgets/home/home_tab_view.dart';
import 'package:telepathy/ui/ui.dart';

/// The main body of the app.
class HomePage extends StatelessWidget {
  const HomePage({super.key});

  @override
  Widget build(BuildContext context) {
    return Title(
      title: 'Telepathy',
      color: const Color(0xFF000000),
      child: _buildPage(context),
    );
  }

  Widget _buildPage(BuildContext context) {
    // Keeps the page above the on-screen keyboard, as Scaffold did.
    final double keyboardInset = MediaQuery.viewInsetsOf(context).bottom;
    return ColoredBox(
      color: context.tp.colors.bgApp,
      // TODO(text-components): remove once TpTextField/TpSelect land.
      child: Material(
        type: MaterialType.transparency,
        child: Padding(
          padding: EdgeInsets.only(bottom: keyboardInset),
          child: _buildBody(context),
        ),
      ),
    );
  }

  Widget _buildBody(BuildContext context) {
    return Padding(
        padding: const EdgeInsets.all(20.0),
        child: SafeArea(
            bottom: false,
            child: LayoutBuilder(
                builder: (BuildContext context, BoxConstraints constraints) {
              const Widget contactsList = SortedContactsList();

              if (constraints.maxWidth > AppConstants.wideLayoutBreakpoint) {
                final bool isCompactWide = context.isCompactWide;
                return Column(
                  children: [
                    Consumer<StateController>(
                      builder: (BuildContext context,
                          StateController stateController, Widget? child) {
                        return Container(
                            constraints: BoxConstraints(
                                maxHeight: isCompactWide
                                    ? AppConstants
                                        .topSectionMaxHeightWideCompact
                                    : AppConstants.topSectionMaxHeightWide),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                // Animated call-details / form area
                                AnimatedSize(
                                  duration: const Duration(milliseconds: 250),
                                  curve: Curves.easeInOut,
                                  alignment: Alignment.centerLeft,
                                  child: stateController.hasLiveCall
                                      ? Row(
                                          mainAxisSize: MainAxisSize.min,
                                          children: [
                                            Container(
                                              constraints: const BoxConstraints(
                                                  maxWidth: 300),
                                              child: const CallDetailsWidget(),
                                            ),
                                            const SizedBox(width: 20),
                                          ],
                                        )
                                      : const SizedBox.shrink(),
                                ),

                                // Contacts list always present, just expands when the left bit collapses
                                Flexible(
                                  fit: FlexFit.loose,
                                  child: stateController.activeRoom != null
                                      ? SizedBox(
                                          // Fill the top section like the
                                          // contacts list does, so the room
                                          // panel doesn't float over dead
                                          // space below it.
                                          height: isCompactWide
                                              ? AppConstants
                                                  .topSectionMaxHeightWideCompact
                                              : AppConstants
                                                  .topSectionMaxHeightWide,
                                          child: const RoomDetailsWidget())
                                      : contactsList,
                                ),
                              ],
                            ));
                      },
                    ),
                    const SizedBox(height: 20),
                    Flexible(
                        fit: FlexFit.loose,
                        child: Row(mainAxisSize: MainAxisSize.min, children: [
                          Container(
                              constraints: const BoxConstraints(maxWidth: 260),
                              decoration: BoxDecoration(
                                color: context.tp.colors.bgRaised,
                                borderRadius: BorderRadius.circular(10.0),
                              ),
                              child: const CallControls()),
                          const SizedBox(width: 20),
                          Flexible(
                              fit: FlexFit.loose,
                              child: Container(
                                  decoration: BoxDecoration(
                                    color: context.tp.colors.bgPanel,
                                    borderRadius: BorderRadius.circular(10.0),
                                  ),
                                  padding: const EdgeInsets.only(
                                      left: 10, right: 10, top: 5, bottom: 10),
                                  child: const ChatWidget()))
                        ])),
                  ],
                );
              } else {
                // Use only the height for the compact decision: this branch
                // is chosen from the padded LayoutBuilder width while
                // `isCompactContacts` reads the unpadded MediaQuery width,
                // so at canvas widths of 620–640px they disagree and the
                // non-compact cap ends up crushing the tab view below.
                final bool isCompact = context.isCompactControls;
                return Column(children: [
                  Container(
                    constraints: BoxConstraints(
                      maxHeight: isCompact
                          ? AppConstants.topSectionMaxHeightNarrowCompact
                          : AppConstants.topSectionMaxHeightNarrow,
                    ),
                    // Mirror the wide layout: while a room call is active
                    // the room panel replaces the contacts list so narrow
                    // windows still expose room state and the hangup control.
                    child: context.watch<StateController>().activeRoom != null
                        ? SizedBox(
                            height: isCompact
                                ? AppConstants.topSectionMaxHeightNarrowCompact
                                : AppConstants.topSectionMaxHeightNarrow,
                            child: const RoomDetailsWidget())
                        : contactsList,
                  ),
                  SizedBox(height: isCompact ? 10 : 20),
                  HomeTabView(tabs: [
                    HomeTab(
                      tab: const TpTab(icon: TpIcons.phone, label: 'Call'),
                      background: context.tp.colors.bgRaised,
                      child: const CallControls(),
                    ),
                    HomeTab(
                      tab: const TpTab(icon: TpIcons.chat, label: 'Chat'),
                      background: context.tp.colors.bgPanel,
                      child: const Padding(
                          padding: EdgeInsets.only(
                              left: 10, right: 10, top: 5, bottom: 10),
                          child: ChatWidget()),
                    ),
                  ])
                ]);
              }
            })));
  }
}
