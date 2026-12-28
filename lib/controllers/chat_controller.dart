import 'dart:typed_data' show BytesBuilder;

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';

/// A file waiting in the composer: its name, its bytes, and where it was read
/// from when it came from disk.
typedef DraftAttachment = (String, Uint8List, {File? file});

/// A received file that the browser took. It can no longer be opened from here.
typedef DownloadedFile = ({String name, int size, String senderId});

/// Held by the send in flight. Only the send that took it can end it with
/// [ChatStateController.endSend].
final class SendClaim {
  SendClaim._();
}

class ChatStateController extends ChangeNotifier {
  static const int _maxCachedImages = 50;

  /// How much memory the previews may hold. Each keeps the file it shows, which
  /// can be as large as one message.
  static const int _maxCachedImageBytes = 64 * 1024 * 1024;
  static const int _maxMessages = 500;

  /// The Rust core enforces the number of files and a frame of 8 MiB per
  /// message. 128 KiB of the frame is kept for the text and the file names.
  static const int maxDraftFiles = 50;
  static const int maxDraftBytes = (8 * 1024 - 128) * 1024;

  /// How much one contact can have waiting in memory for the user to save.
  static const int maxWaitingFiles = 200;
  static const int maxWaitingBytes = 128 * 1024 * 1024;

  /// Received files the user has neither saved nor discarded, oldest first.
  /// They outlast their call, because the other side can end it at any time.
  List<ChatAttachment> get waitingFiles => List.unmodifiable(_waitingFiles);
  final List<ChatAttachment> _waitingFiles = [];

  /// What the user saved on the web since the app was opened, newest first. It is
  /// not stored, because the names tell who sent what.
  List<DownloadedFile> get downloadedFiles =>
      List.unmodifiable(_downloadedFiles.reversed);
  final List<DownloadedFile> _downloadedFiles = [];

  bool _disposed = false;

  List<ChatEntry> messages = [];

  List<DraftAttachment> attachments = [];

  /// Whether a direct call is active.
  bool get active => _active;
  bool _active = false;

  TextEditingController messageInput = TextEditingController();

  final SoundPlayer soundPlayer;

  final StateController _calls;

  /// The id of the contact in the direct call that the conversation and
  /// draft belong to, or null outside a direct call.
  String? _callContactId;

  /// Whether a message is with the backend. A second send would hand it
  /// the same draft again, so it waits for the first to finish.
  bool get sending => _claim != null;
  SendClaim? _claim;

  /// Returns null when a send is in flight or the chat is closed.
  SendClaim? beginSend() {
    if (_claim != null || !active) return null;
    final SendClaim claim = _claim = SendClaim._();
    notifyListeners();
    return claim;
  }

  /// Ends the send that took [claim], unless its call ended first.
  void endSend(SendClaim claim) {
    if (_claim != claim) return;
    _claim = null;
    notifyListeners();
  }

  /// Changes whenever the chat moves to another call or to no call, so that
  /// asynchronous work can tell whether the call it started in is still on
  /// screen. The same contact calling again is a new call.
  int get callGeneration => _callGeneration;
  int _callGeneration = 0;

  /// Follows [calls] for as long as this controller lives, even while no chat
  /// panel is built, so that nothing written for one contact can reach another.
  ChatStateController(this.soundPlayer, StateController calls)
      : _calls = calls {
    calls.addListener(_followCalls);
    _adoptCall(calls.activeContact?.id());
  }

  void _followCalls() {
    if (_adoptCall(_calls.activeContact?.id())) notifyListeners();
  }

  /// Makes the chat belong to the direct call with [contactId], or to no
  /// call when it is null. Returns whether anything changed.
  bool _adoptCall(String? contactId) {
    final bool callActive = contactId != null;
    if (contactId == _callContactId && active == callActive) return false;
    _callGeneration++;
    _claim = null;
    if (_callContactId != null && contactId != _callContactId) {
      // The call the conversation and draft belong to is over.
      _clear();
    }
    _callContactId = contactId;
    _active = callActive;
    return true;
  }

  void messageReceived(ReceivedChat message) {
    final ChatEntry entry = ChatEntry(
        text: message.text,
        time: message.time,
        sent: false,
        attachments: [
          for (final ChatFile file in message.attachments)
            _holdFile(message.peerId, file),
        ]);
    // A message can arrive after its call ended. Its files wait, but it is
    // not shown in the conversation of a later call.
    if (message.callId == _calls.callId) {
      _addEntry(entry);
      for (final ChatAttachment attachment in entry.attachments) {
        final Uint8List? data = attachment.data;
        if (data != null) _showPreview(attachment, data);
      }
    }

    notifyListeners();

    // TODO there is no message received sound asset
  }

  /// Keeps [file] in memory for the user to accept, if [peerId] has room left.
  ChatAttachment _holdFile(String peerId, ChatFile file) {
    final Iterable<ChatAttachment> held = _waitingFiles
        .where((ChatAttachment waiting) => waiting.senderId == peerId);
    final int heldBytes = held.fold(
        0, (int sum, ChatAttachment waiting) => sum + waiting.data!.length);
    final bool fits = held.length < maxWaitingFiles &&
        heldBytes + file.data.length <= maxWaitingBytes;

    final ChatAttachment attachment = ChatAttachment(
      sanitizeFileName(file.name),
      size: file.data.length,
      data: fits ? file.data : null,
      senderId: peerId,
      state: fits ? AttachmentState.waiting : AttachmentState.refused,
    );
    if (fits) _waitingFiles.add(attachment);
    return attachment;
  }

  /// Saves a waiting file. Returns false when that failed, and the file then
  /// waits again.
  Future<bool> saveFile(ChatAttachment attachment) async {
    if (attachment.state != AttachmentState.waiting) return true;
    attachment.state = AttachmentState.saving;
    notifyListeners();

    final File? file = await saveToDownloads(attachment.data!, attachment.name);
    if (file == null) {
      attachment.state = AttachmentState.waiting;
    } else {
      attachment
        ..state = AttachmentState.ready
        ..file = file
        ..name = p.basename(file.path)
        ..data = null;
      _waitingFiles.remove(attachment);
      if (kIsWeb) {
        _downloadedFiles.add((
          name: attachment.name,
          size: attachment.size!,
          senderId: attachment.senderId!,
        ));
      }
    }
    if (!_disposed) notifyListeners();
    return file != null;
  }

  void discardFile(ChatAttachment attachment) {
    if (attachment.state != AttachmentState.waiting) return;
    _waitingFiles.remove(attachment);
    _release(attachment, AttachmentState.discarded);
  }

  /// Shows that the file of [attachment] is gone from this device.
  void fileDeleted(ChatAttachment attachment) =>
      _release(attachment, AttachmentState.deleted);

  /// Shows that the received file at [path] is gone, in the chat that still has it.
  void fileDeletedAt(String path) {
    for (final ChatEntry entry in messages) {
      for (final ChatAttachment attachment in entry.attachments) {
        if (!entry.sent && attachment.file?.path == path) {
          fileDeleted(attachment);
        }
      }
    }
  }

  void _release(ChatAttachment attachment, AttachmentState state) {
    attachment
      ..state = state
      ..file = null
      ..data = null
      ..dropPreview();
    notifyListeners();
  }

  /// Reads a file into the composer, unless [size] already rules it out.
  /// Returns false when it does not fit beside the others. A file whose call,
  /// [generation], ended during the read is dropped.
  Future<bool> addAttachment(
    String name,
    Stream<List<int>> Function() read, {
    required int generation,
    int? size,
    File? file,
  }) async {
    bool callEnded() => !active || generation != _callGeneration;

    if (callEnded()) return true;
    if (!_draftHasRoomFor(size ?? 0)) return false;

    // The reported size can be missing or wrong, so what arrives is counted.
    final BytesBuilder bytes = BytesBuilder(copy: false);
    await for (final List<int> chunk in read()) {
      if (callEnded()) return true;
      if (!_draftHasRoomFor(bytes.length + chunk.length)) return false;
      bytes.add(chunk);
    }
    if (callEnded()) return true;
    // Another file can have taken the room since the last chunk.
    if (!_draftHasRoomFor(bytes.length)) return false;

    attachments.add((_uniqueName(name), bytes.takeBytes(), file: file));
    notifyListeners();
    return true;
  }

  bool _draftHasRoomFor(int size) {
    final int used = attachments.fold(
        0, (int sum, DraftAttachment attachment) => sum + attachment.$2.length);
    return attachments.length < maxDraftFiles && used + size <= maxDraftBytes;
  }

  /// Numbers [name] when the draft already has it, as in "notes (1).txt",
  /// because the composer tells its files apart by name.
  String _uniqueName(String name) {
    final String stem = p.basenameWithoutExtension(name);
    final String extension = p.extension(name);
    String candidate = name;
    for (int copy = 1;
        attachments.any((DraftAttachment draft) => draft.$1 == candidate);
        copy++) {
      candidate = '$stem ($copy)$extension';
    }
    return candidate;
  }

  void _addEntry(ChatEntry entry) {
    messages.add(entry);
    if (messages.length > _maxMessages) _dropPreviews(messages.removeAt(0));
  }

  void _dropPreviews(ChatEntry entry) {
    for (final ChatAttachment attachment in entry.attachments) {
      attachment.dropPreview();
    }
  }

  /// Shows [data] in the row of [attachment] when it is an image. The oldest
  /// previews give way once there are too many to keep in memory.
  void _showPreview(ChatAttachment attachment, Uint8List data) {
    if (!isImageName(attachment.name)) return;
    attachment.preview = Image(
      image: ResizeImage(
        MemoryImage(data),
        width: 800,
        height: 800,
        policy: ResizeImagePolicy.fit,
      ),
      fit: BoxFit.contain,
      filterQuality: FilterQuality.medium,
      // Close to the final height, so that the chat hardly moves once the image
      // is decoded.
      frameBuilder: (_, Widget child, int? frame, bool loaded) =>
          loaded || frame != null ? child : const SizedBox(height: 200),
      errorBuilder: (_, __, ___) {
        // A peer can call anything an image. The name alone is shown then.
        WidgetsBinding.instance.addPostFrameCallback((_) {
          attachment.dropPreview();
          if (!_disposed) notifyListeners();
        });
        return const SizedBox.shrink();
      },
    );
    attachment.previewBytes = data.length;

    int images = 0;
    int bytes = 0;
    for (final ChatEntry entry in messages.reversed) {
      for (final ChatAttachment attachment in entry.attachments.reversed) {
        if (attachment.preview == null) continue;
        images++;
        bytes += attachment.previewBytes;
        if (images > _maxCachedImages || bytes > _maxCachedImageBytes) {
          attachment.dropPreview();
        }
      }
    }
  }

  void clearState() {
    _clear();
    notifyListeners();
  }

  void _clear() {
    messages.forEach(_dropPreviews);
    messages.clear();
    attachments.clear();
    messageInput.clear();
  }

  void clearInput() {
    messageInput.clear();
    attachments.clear();
    notifyListeners();
  }

  /// Shows [message] and takes what was sent out of the composer. Text typed
  /// and files attached since the send started stay.
  void messageSent(
    ChatMessage message, {
    required String sentText,
    required List<DraftAttachment> sentAttachments,
  }) {
    final ChatEntry entry = ChatEntry(
      text: message.text,
      time: message.time(),
      sent: true,
      attachments: [
        for (final (String name, Uint8List data, :File? file)
            in sentAttachments)
          ChatAttachment(name, file: file, size: data.length),
      ],
    );
    _addEntry(entry);
    for (final (int index, (_, Uint8List data, file: _))
        in sentAttachments.indexed) {
      _showPreview(entry.attachments[index], data);
    }
    // Compares the content too, because the user can have removed a file during
    // the send and attached another one under its name.
    attachments.removeWhere(sentAttachments.contains);
    final String current = messageInput.text;
    if (sentText.isNotEmpty && current.startsWith(sentText)) {
      final String rest = current.substring(sentText.length);
      messageInput.value = TextEditingValue(
        text: rest,
        selection: TextSelection.collapsed(offset: rest.length),
      );
    } else if (current == sentText) {
      messageInput.clear();
    }
    notifyListeners();
  }

  void removeAttachment(String name) {
    attachments.removeWhere((attachment) => attachment.$1 == name);
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _calls.removeListener(_followCalls);
    super.dispose();
  }
}
