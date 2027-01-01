import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/constants/app_constants.dart';
import 'package:telepathy/widgets/home/layout_context.dart';
import 'package:telepathy/widgets/call/call.dart';
import 'package:telepathy/widgets/chat/chat.dart';
import 'package:telepathy/widgets/contacts/contacts.dart';
import 'package:telepathy/widgets/home/home_tab_view.dart';
import 'package:telepathy/ui/ui.dart';

class HomePage extends StatelessWidget {
  const HomePage({super.key, this.tabController});

  final PageController? tabController;

  @override
  Widget build(BuildContext context) {
    return Title(
      title: 'Telepathy',
      color: const Color(0xFF000000),
      child: _buildPage(context),
    );
  }

  Widget _buildPage(BuildContext context) {
    // Keeps the page above the on-screen keyboard. One that belongs to a dialog
    // leaves the page behind it alone.
    final double keyboardInset = ModalRoute.isCurrentOf(context) ?? true
        ? MediaQuery.viewInsetsOf(context).bottom
        : 0;
    final bool isTyping = keyboardInset > 0;
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      excludeFromSemantics: true,
      // An iPhone's keyboard has no key that only closes it.
      onTap:
          isTyping ? () => FocusManager.instance.primaryFocus?.unfocus() : null,
      child: ColoredBox(
        color: context.tp.colors.bgApp,
        child: Padding(
          padding: EdgeInsets.only(bottom: keyboardInset),
          child: _buildBody(context, isTyping: isTyping),
        ),
      ),
    );
  }

  Widget _buildBody(BuildContext context, {required bool isTyping}) {
    final bool isShortWide = context.isShortWide;
    // A keyboard leaves a short window little more than the chat's text field.
    final bool isTight = isShortWide && isTyping;
    return Padding(
        padding: isTight
            ? const EdgeInsets.fromLTRB(20, 0, 20, 4)
            : isShortWide
                ? const EdgeInsets.fromLTRB(20, 8, 20, 16)
                : const EdgeInsets.all(20.0),
        child: SafeArea(
            bottom: false,
            child: LayoutBuilder(
                builder: (BuildContext context, BoxConstraints constraints) {
              const Widget contactsList = SortedContactsList();

              if (constraints.maxWidth > AppConstants.wideLayoutBreakpoint &&
                  !isShortWide) {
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
                                  padding: EdgeInsets.only(top: 5, bottom: 10),
                                  child: ChatWidget()))
                        ])),
                  ],
                );
              } else {
                // Decided by height alone. `isCompactContacts` reads the
                // unpadded window width, which still counts as wide between 600
                // and 640 px.
                final bool isCompact = context.isCompactControls;
                final bool inRoom =
                    context.watch<StateController>().activeRoom != null;
                final double topHeight = isCompact
                    ? AppConstants.topSectionMaxHeightNarrowCompact
                    : AppConstants.topSectionMaxHeightNarrow;
                // One Flex for both directions, so that turning a phone keeps the
                // selected tab.
                return Flex(
                    direction: isShortWide ? Axis.horizontal : Axis.vertical,
                    children: [
                      if (isShortWide)
                        Expanded(
                            child: SizedBox.expand(
                                child: inRoom
                                    ? const RoomDetailsWidget(
                                        showsStatistics: true)
                                    : contactsList))
                      else
                        Container(
                          constraints: BoxConstraints(maxHeight: topHeight),
                          child: inRoom
                              ? SizedBox(
                                  height: topHeight,
                                  child: const RoomDetailsWidget(
                                      showsStatistics: true))
                              : contactsList,
                        ),
                      SizedBox.square(dimension: isCompact ? 10 : 20),
                      HomeTabView(
                          pageController: tabController,
                          showHeader: !isTight,
                          tabs: [
                            const HomeTab(
                              tab: TpTab(icon: TpIcons.phone, label: 'Call'),
                              child: CallControls(),
                            ),
                            HomeTab(
                              tab: const TpTab(
                                  icon: TpIcons.chat, label: 'Chat'),
                              child: Padding(
                                  padding: isTight
                                      ? EdgeInsets.zero
                                      : const EdgeInsets.only(
                                          top: 5, bottom: 10),
                                  child: const ChatWidget()),
                            ),
                          ])
                    ]);
              }
            })));
  }
}
