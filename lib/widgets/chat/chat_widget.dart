import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_list.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_menu.dart';
import 'package:telepathy/widgets/chat/message_item.dart';
import 'package:telepathy/widgets/chat/attachments/selected_attachments.dart';
import 'package:telepathy/ui/ui.dart';

class ChatWidget extends StatefulWidget {
  const ChatWidget({super.key});

  @override
  State<StatefulWidget> createState() => ChatWidgetState();
}

class ChatWidgetState extends State<ChatWidget> {
  /// Between the content and the edge of the panel, where the scrollbar is.
  static const double _inset = 10;

  /// How far beyond the visible part messages are laid out. Their heights differ a
  /// lot, and the scrollbar jumps while the list has to guess them.
  static const double _laidOutAhead = 2000;

  final FocusNode _focusNode = FocusNode();
  final ScrollController _scroll = ScrollController();

  /// Whether the user left the chat at its newest message, which then stays in view.
  bool _atNewest = true;
  late final ChatInputController _chatInputController;
  late final StateController _stateController;

  @override
  void initState() {
    super.initState();
    _stateController = context.read<StateController>();
    final ChatStateController chatStateController =
        context.read<ChatStateController>();

    _chatInputController = ChatInputController(
      chatStateController: chatStateController,
      focusNode: _focusNode,
    )..init();
  }

  @override
  void dispose() {
    _chatInputController.dispose();
    _focusNode.dispose();
    _scroll.dispose();
    super.dispose();
  }

  bool _trackScroll(ScrollUpdateNotification notification) {
    // Any move up counts, because a trackpad scrolls by a few pixels at a time.
    if ((notification.scrollDelta ?? 0) < 0) {
      _atNewest = false;
    } else if (notification.metrics.extentAfter < 40) {
      _atNewest = true;
    }
    return false;
  }

  /// Runs when a message arrives, and again when its images are decoded.
  bool _followNewest(ScrollMetricsNotification notification) {
    if (_atNewest && notification.metrics.extentAfter > 0) {
      _scroll.jumpTo(notification.metrics.maxScrollExtent);
    }
    return false;
  }

  void sendMessage(String text) async {
    final chatStateController = context.read<ChatStateController>();
    final telepathy = context.read<Telepathy>();

    if (!chatStateController.active) return;
    if (text.isEmpty && chatStateController.attachments.isEmpty) return;

    final Contact? contact = _stateController.activeContact;
    // Chat is only supported for direct contact calls right now (not rooms).
    if (contact == null) return;

    // One send at a time: a second would hand the backend the same draft.
    final SendClaim? claim = chatStateController.beginSend();
    if (claim == null) return;
    try {
      await _deliver(
        chatStateController,
        telepathy,
        contact,
        text,
      );
    } finally {
      chatStateController.endSend(claim);
    }
  }

  Future<void> _deliver(
    ChatStateController chatStateController,
    Telepathy telepathy,
    Contact contact,
    String text,
  ) async {
    final int generation = chatStateController.callGeneration;
    // What the send takes out of the composer; the user can keep typing.
    final List<DraftAttachment> sentAttachments =
        List<DraftAttachment>.of(chatStateController.attachments);

    try {
      ChatMessage message = telepathy.buildChat(
        contact: contact,
        text: text,
        attachments: [
          for (final (name, bytes, file: _) in sentAttachments) (name, bytes),
        ],
      );
      await telepathy.sendChat(message: message);

      message.clearAttachments();
      // The call can end or change while the message is in flight. Its
      // conversation and draft belong to the call that sent it.
      if (generation != chatStateController.callGeneration) return;
      _atNewest = true;
      chatStateController.messageSent(message,
          sentText: text, sentAttachments: sentAttachments);
    } on DartError catch (error) {
      if (!mounted || generation != chatStateController.callGeneration) {
        return;
      }
      showErrorDialog(context, 'Message Send Failed', error.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    final chatStateController = context.watch<ChatStateController>();

    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Flexible(
            fit: FlexFit.loose,
            child: NotificationListener<ScrollUpdateNotification>(
              onNotification: _trackScroll,
              child: NotificationListener<ScrollMetricsNotification>(
                onNotification: _followNewest,
                child: ListView.builder(
                    controller: _scroll,
                    // A trackpad drags too, and types on a keyboard of its own.
                    keyboardDismissBehavior: TpDensity.usesTouchTargets
                        ? ScrollViewKeyboardDismissBehavior.onDrag
                        : ScrollViewKeyboardDismissBehavior.manual,
                    scrollCacheExtent:
                        const ScrollCacheExtent.pixels(_laidOutAhead),
                    padding: const EdgeInsets.fromLTRB(_inset, 8, _inset, 0),
                    itemCount: chatStateController.messages.length,
                    itemBuilder: (BuildContext context, int index) {
                      final ChatEntry entry =
                          chatStateController.messages[index];

                      return MessageItem(
                        entry: entry,
                        isSender: entry.sent,
                        onShowAttachmentMenu: showAttachmentMenu,
                        onShowImagePreview: showImagePreview,
                        onSaveFile: (ChatAttachment attachment) => unawaited(
                            saveReceivedFile(
                                context, chatStateController, attachment)),
                        onDiscardFile: chatStateController.discardFile,
                      );
                    }),
              ),
            )),
        Consumer<StateController>(builder:
            (BuildContext context, StateController stateController, _) {
          return Padding(
              padding: const EdgeInsets.symmetric(horizontal: _inset),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SelectedAttachments(
                    attachments: chatStateController.attachments,
                    onRemove: chatStateController.removeAttachment,
                  ),
                  const SizedBox(height: 7),
                  Container(
                    height: 50,
                    decoration: BoxDecoration(
                      color: context.tp.colors.bgRaised,
                      borderRadius: BorderRadius.circular(10.0),
                      border: Border.all(
                          color: chatStateController.active
                              ? context.tp.colors.borderStrong
                              : context.tp.colors.borderMuted),
                    ),
                    padding: EdgeInsets.symmetric(
                        horizontal: chatStateController.active ? 4 : 12),
                    child: Row(
                      mainAxisAlignment: MainAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (chatStateController.active)
                          TpIconButton(
                            semanticLabel: 'Attach file',
                            onPressed: _chatInputController.chooseFile,
                            icon: const TpIcon(
                              TpIcons.attachment,
                              semanticLabel: 'Attachment button icon',
                              size: 26,
                            ),
                          ),
                        Flexible(
                            fit: FlexFit.loose,
                            child: TpTextField.bare(
                              focusNode: _focusNode,
                              controller: chatStateController.messageInput,
                              enabled: chatStateController.active,
                              onSubmitted: (message) {
                                sendMessage(message);
                              },
                              hint: chatStateController.active
                                  ? 'Message'
                                  : 'Chat disabled',
                              padding:
                                  const EdgeInsets.symmetric(horizontal: 2),
                            )),
                        if (chatStateController.active)
                          TpIconButton(
                            semanticLabel: 'Send message',
                            onPressed: chatStateController.sending
                                ? null
                                : () {
                                    String message =
                                        chatStateController.messageInput.text;
                                    sendMessage(message);
                                  },
                            icon: const TpIcon(
                              TpIcons.send,
                              semanticLabel: 'Send button icon',
                              size: 32,
                            ),
                          )
                      ],
                    ),
                  ),
                ],
              ));
        }),
      ],
    );
  }

  void showAttachmentMenu(Offset position, ChatAttachment attachment) {
    final ChatStateController chat = context.read<ChatStateController>();
    unawaited(showChatAttachmentMenu(
      context,
      globalPosition: position,
      file: attachment.file!,
      onDeleted: attachment.senderId == null
          ? null
          : () => chat.fileDeleted(attachment),
    ));
  }

  void showImagePreview(Image image) {
    unawaited(showTpDialog<void>(
      context: context,
      builder: (BuildContext context) {
        return GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => Navigator.of(context).pop(),
          child: Center(
            child: Semantics(
              image: true,
              label: 'Attachment preview',
              child: image,
            ),
          ),
        );
      },
    ));
  }
}
