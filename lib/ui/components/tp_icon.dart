import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';

/// Asset paths of the app's icon set. All icons share a 24 x 24 viewBox,
/// a 2.5 px round-capped stroke, and are drawn in white so they can be
/// tinted.
abstract final class TpIcons {
  static const String attachment = 'assets/icons/Attachment.svg';
  static const String back = 'assets/icons/Back.svg';
  static const String chat = 'assets/icons/Chat.svg';
  static const String checkCircle = 'assets/icons/CheckCircle.svg';
  static const String close = 'assets/icons/Close.svg';
  static const String copy = 'assets/icons/Copy.svg';
  static const String download = 'assets/icons/Download.svg';
  static const String dropdownDown = 'assets/icons/DropdownDown.svg';
  static const String dropdownUp = 'assets/icons/DropdownUp.svg';
  static const String edit = 'assets/icons/Edit.svg';
  static const String errorCircle = 'assets/icons/ErrorCircle.svg';
  static const String externalLink = screenshare;
  static const String file = 'assets/icons/File.svg';
  static const String group = 'assets/icons/Group.svg';
  static const String hamburgerClosed = 'assets/icons/HamburgerClosed.svg';
  static const String hamburgerOpened = 'assets/icons/HamburgerOpened.svg';
  static const String image = 'assets/icons/Image.svg';
  static const String latency = 'assets/icons/Latency.svg';
  static const String mail = 'assets/icons/Mail.svg';
  static const String microphone = 'assets/icons/Microphone.svg';
  static const String microphoneOff = 'assets/icons/MicrophoneOff.svg';
  static const String more = 'assets/icons/More.svg';
  static const String offline = 'assets/icons/Offline.svg';
  static const String phone = 'assets/icons/Phone.svg';
  static const String phoneOff = 'assets/icons/PhoneOff.svg';
  static const String plus = 'assets/icons/Plus.svg';
  static const String profile = 'assets/icons/Profile.svg';
  static const String restart = 'assets/icons/Restart.svg';
  static const String screenshare = 'assets/icons/Screenshare.svg';
  static const String send = 'assets/icons/Send.svg';
  static const String settings = 'assets/icons/Settings.svg';
  static const String shieldOff = 'assets/icons/ShieldOff.svg';
  static const String shieldYes = 'assets/icons/ShieldYes.svg';
  static const String speaker = 'assets/icons/Speaker.svg';
  static const String speakerOff = 'assets/icons/SpeakerOff.svg';
  static const String trash = 'assets/icons/Trash.svg';
  static const String upload = 'assets/icons/Upload.svg';
  static const String warning = 'assets/icons/Warning.svg';
}

/// An icon from [TpIcons], optionally tinted with [color].
class TpIcon extends StatelessWidget {
  const TpIcon(
    this.asset, {
    super.key,
    this.size = 24,
    this.color,
    this.semanticLabel,
  });

  final String asset;
  final double size;

  /// Tint applied to the white strokes. Null keeps the asset's colors.
  final Color? color;

  /// Accessible description. Leave null for decorative icons.
  final String? semanticLabel;

  @override
  Widget build(BuildContext context) {
    return SvgPicture.asset(
      asset,
      width: size,
      height: size,
      colorFilter:
          color == null ? null : ColorFilter.mode(color!, BlendMode.srcIn),
      semanticsLabel: semanticLabel,
      excludeFromSemantics: semanticLabel == null,
    );
  }
}
