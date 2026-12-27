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
    // Keeps the page above the on-screen keyboard.
    final double keyboardInset = MediaQuery.viewInsetsOf(context).bottom;
    return ColoredBox(
      color: context.tp.colors.bgApp,
      child: Padding(
        padding: EdgeInsets.only(bottom: keyboardInset),
        child: _buildBody(context),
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
                                Flexible(
                                  fit: FlexFit.loose,
                                  child: stateController.activeRoom != null
                                      ? SizedBox(
                                          // As tall as the contacts list it
                                          // replaces.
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
                          ConstrainedBox(
                              constraints: const BoxConstraints(maxWidth: 260),
                              child: const TpSurface(child: CallControls())),
                          const SizedBox(width: 20),
                          const Flexible(
                              fit: FlexFit.loose,
                              child: TpSurface(
                                  padding: EdgeInsets.only(
                                      left: 10, right: 10, top: 5, bottom: 10),
                                  child: ChatWidget()))
                        ])),
                  ],
                );
              } else {
                // Decided by height alone. `isCompactContacts` reads the
                // unpadded window width, which still counts as wide between 600
                // and 640 px.
                final bool isCompact = context.isCompactControls;
                return Column(children: [
                  Container(
                    constraints: BoxConstraints(
                      maxHeight: isCompact
                          ? AppConstants.topSectionMaxHeightNarrowCompact
                          : AppConstants.topSectionMaxHeightNarrow,
                    ),
                    child: context.watch<StateController>().activeRoom != null
                        ? SizedBox(
                            height: isCompact
                                ? AppConstants.topSectionMaxHeightNarrowCompact
                                : AppConstants.topSectionMaxHeightNarrow,
                            child: const RoomDetailsWidget())
                        : contactsList,
                  ),
                  SizedBox(height: isCompact ? 10 : 20),
                  const HomeTabView(tabs: [
                    HomeTab(
                      tab: TpTab(icon: TpIcons.phone, label: 'Call'),
                      child: CallControls(),
                    ),
                    HomeTab(
                      tab: TpTab(icon: TpIcons.chat, label: 'Chat'),
                      child: Padding(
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
