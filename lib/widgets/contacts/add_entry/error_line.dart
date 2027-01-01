import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

class ErrorLine extends StatelessWidget {
  final String message;

  const ErrorLine(this.message, {super.key});

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(top: 10),
      child: Text(
        message,
        style: context.tp.type.caption
            .copyWith(color: context.tp.colors.dangerText),
      ),
    );
  }
}
