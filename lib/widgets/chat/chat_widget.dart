import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/widgets/chat/attachment_menu.dart';
import 'package:telepathy/widgets/chat/message_item.dart';
import 'package:telepathy/widgets/chat/selected_attachments.dart';
import 'package:telepathy/ui/ui.dart';

class ChatWidget extends StatefulWidget {
  const ChatWidget({super.key});

  @override
  State<StatefulWidget> createState() => ChatWidgetState();
}

class ChatWidgetState extends State<ChatWidget> {
  final FocusNode _focusNode = FocusNode();
  late final ChatInputController _chatInputController;
  late final StateController _stateController;

  @override
  void initState() {
    super.initState();
    _stateController = context.read<StateController>();
    _stateController.addListener(_onStateControllerChange);

    _chatInputController = ChatInputController(
      chatStateController: context.read<ChatStateController>(),
      focusNode: _focusNode,
    )..init();

    // The chat panel can be built after the call started: the narrow layout
    // builds its chat tab only when it is first opened. Adopt the current
    // call state now instead of waiting for the next state change.
    final ChatStateController chatStateController =
        context.read<ChatStateController>();
    final bool desiredActive = _stateController.activeContact != null;
    if (desiredActive && !chatStateController.active) {
      // A plain field update: nothing has been built from it yet.
      chatStateController.active = true;
    } else if (!desiredActive && chatStateController.active) {
      // Clearing notifies listeners, which is not allowed mid-build.
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _onStateControllerChange();
      });
    }

    // NOTE: keyboard focus + paste handling are managed by [_chatInputController].
  }

  @override
  void dispose() {
    _stateController.removeListener(_onStateControllerChange);
    _chatInputController.dispose();
    _focusNode.dispose();
    super.dispose();
  }

  void sendMessage(String text) async {
    final chatStateController = context.read<ChatStateController>();
    final telepathy = context.read<Telepathy>();

    if (!chatStateController.active) return;
    if (text.isEmpty && chatStateController.attachments.isEmpty) return;

    final Contact? contact = _stateController.activeContact;
    // Chat is only supported for direct contact calls right now (not rooms).
    if (contact == null) return;

    try {
      ChatMessage message = telepathy.buildChat(
          contact: contact,
          text: text,
          attachments: chatStateController.attachments);
      await telepathy.sendChat(message: message);

      message.clearAttachments();
      chatStateController.messages.add(message);
      chatStateController.clearInput();
    } on DartError catch (error) {
      if (!mounted) return;
      showErrorDialog(context, 'Message Send Failed', error.message);
    }
  }

  void _onStateControllerChange() {
    final chatStateController = context.read<ChatStateController>();

    // Only enable chat when a direct contact is active.
    final bool desiredActive = _stateController.activeContact != null;

    if (desiredActive == chatStateController.active) {
      return;
    } else if (!desiredActive && chatStateController.active) {
      chatStateController.clearState();
    }

    setState(() {
      chatStateController.active = desiredActive;
    });
  }

  @override
  Widget build(BuildContext context) {
    final chatStateController = context.watch<ChatStateController>();
    final profilesController = context.read<ProfilesController>();

    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Flexible(
            fit: FlexFit.loose,
            child: ListView.builder(
                itemCount: chatStateController.messages.length,
                itemBuilder: (BuildContext context, int index) {
                  ChatMessage message = chatStateController.messages[index];
                  bool sender =
                      message.isSender(identity: profilesController.peerId);

                  return MessageItem(
                    message: message,
                    isSender: sender,
                    files: chatStateController.files,
                    onShowAttachmentMenu: showAttachmentMenu,
                    onShowImagePreview: showImagePreview,
                  );
                })),
        Consumer<StateController>(builder:
            (BuildContext context, StateController stateController, _) {
          return Column(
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
                          padding: const EdgeInsets.symmetric(horizontal: 2),
                        )),
                    if (chatStateController.active)
                      TpIconButton(
                        semanticLabel: 'Send message',
                        onPressed: () {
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
          );
        }),
      ],
    );
  }

  void showAttachmentMenu(Offset position, File? file) {
    showChatAttachmentMenu(context, globalPosition: position, file: file);
  }

  void showImagePreview(Image image) {
    showTpDialog<void>(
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
    );
  }
}
