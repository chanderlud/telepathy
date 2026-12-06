// TODO(text-components): drop this import once TpTextField lands; the
// create-profile name field is the only Material widget left here.
// ignore: deprecated_member_use
import 'package:flutter/material.dart'
    show
        InputDecoration,
        Material,
        MaterialType,
        TextField,
        UnderlineInputBorder,
        WidgetStateInputBorder;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';

class ProfileSettings extends StatefulWidget {
  const ProfileSettings({super.key});

  @override
  ProfileSettingsState createState() => ProfileSettingsState();
}

class ProfileSettingsState extends State<ProfileSettings> {
  final TextEditingController _profileNameInput = TextEditingController();
  String? _profileNameError;

  String? _deleteProfileError;

  InputDecoration _profileNameInputDecoration(BuildContext context) {
    if (_profileNameError == null) {
      return const InputDecoration(labelText: 'Name');
    }

    final errorColor = context.tp.colors.dangerText;
    final errorHoverColor = Color(darkenColor(errorColor.toARGB32(), 0.16));

    return InputDecoration(
      labelText: 'Name',
      errorText: _profileNameError,
      labelStyle: WidgetStateTextStyle.resolveWith((Set<WidgetState> states) {
        return TextStyle(
          color: states.contains(WidgetState.hovered)
              ? errorHoverColor
              : errorColor,
        );
      }),
      floatingLabelStyle:
          WidgetStateTextStyle.resolveWith((Set<WidgetState> states) {
        return TextStyle(
          color: states.contains(WidgetState.hovered)
              ? errorHoverColor
              : errorColor,
        );
      }),
      border: WidgetStateInputBorder.resolveWith((Set<WidgetState> states) {
        final hovered = states.contains(WidgetState.hovered);
        final focused = states.contains(WidgetState.focused);

        return UnderlineInputBorder(
          borderSide: BorderSide(
            color: hovered ? errorHoverColor : errorColor,
            width: focused ? 2 : 1,
          ),
        );
      }),
    );
  }

  void _createProfile(
    BuildContext dialogContext,
    ProfilesController profilesController,
    StateSetter setDialogState,
  ) {
    final profileName = _profileNameInput.text.trim();

    if (profileName.isEmpty) {
      setDialogState(() {
        _profileNameError = 'Profile name is required.';
      });
      return;
    }

    final profileNameExists = profilesController.profiles.values.any(
      (Profile profile) =>
          profile.nickname.trim().toLowerCase() == profileName.toLowerCase(),
    );

    if (profileNameExists) {
      setDialogState(() {
        _profileNameError = 'A profile named "$profileName" already exists.';
      });
      return;
    }

    profilesController.createProfile(profileName);
    _profileNameInput.clear();
    _profileNameError = null;
    Navigator.of(dialogContext).pop();
  }

  void _showDeleteDialog(
    BuildContext context,
    Profile profile,
    ProfilesController profilesController,
    Telepathy telepathy,
  ) {
    setState(() {
      _deleteProfileError = null;
    });
    showTpDialog<void>(
      context: context,
      builder: (BuildContext dialogContext) {
        return StatefulBuilder(
            builder: (BuildContext dialogContext, StateSetter setDialogState) {
          return TpDialog(
            title: const Text('Delete Profile'),
            content: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Text('Are you sure you want to delete this profile?'),
                if (_deleteProfileError != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 12),
                    child: Text(
                      _deleteProfileError!,
                      style: TextStyle(
                        color: dialogContext.tp.colors.dangerText,
                      ),
                    ),
                  ),
              ],
            ),
            actions: [
              TpButton(
                label: 'Cancel',
                variant: TpButtonVariant.ghost,
                onPressed: () {
                  Navigator.of(dialogContext).pop();
                },
              ),
              TpButton(
                label: 'Delete',
                variant: TpButtonVariant.danger,
                onPressed: profilesController.isIdentitySwitchPending
                    ? null
                    : () async {
                        final navigator = Navigator.of(dialogContext);
                        try {
                          await profilesController.removeProfile(
                            profile.id,
                            telepathy: telepathy,
                          );
                          if (mounted) {
                            navigator.pop();
                          }
                        } catch (error) {
                          DebugConsole.warn(
                            'delete of profile ${profile.id} failed: $error',
                          );
                          if (!mounted) {
                            return;
                          }
                          if (!profilesController.profiles
                              .containsKey(profile.id)) {
                            navigator.pop();
                            TpToast.show(
                              this.context,
                              'Profile deleted. Cleanup will retry at next startup.',
                              // The SnackBar this replaced used Material's
                              // default 4 s duration.
                              duration: const Duration(seconds: 4),
                            );
                            return;
                          }
                          setDialogState(() {
                            _deleteProfileError =
                                'Could not delete profile. Please try again.';
                          });
                        }
                      },
              ),
            ],
          );
        });
      },
    );
  }

  void _showCreateDialog(ProfilesController profilesController) {
    _profileNameError = null;
    showTpDialog<void>(
      context: context,
      builder: (BuildContext context) {
        return StatefulBuilder(
          builder: (BuildContext context, StateSetter setDialogState) {
            return CallbackShortcuts(
              bindings: <ShortcutActivator, VoidCallback>{
                const SingleActivator(LogicalKeyboardKey.enter): () =>
                    _createProfile(context, profilesController, setDialogState),
              },
              child: TpDialog(
                title: const Text('Create Profile'),
                // TODO(text-components): remove once TpTextField/TpSelect land
                content: Material(
                  type: MaterialType.transparency,
                  child: TextField(
                    decoration: _profileNameInputDecoration(context),
                    controller: _profileNameInput,
                    onChanged: (_) {
                      if (_profileNameError == null) return;

                      setDialogState(() {
                        _profileNameError = null;
                      });
                    },
                    onSubmitted: (_) => _createProfile(
                        context, profilesController, setDialogState),
                  ),
                ),
                actions: [
                  TpButton(
                    label: 'Create',
                    onPressed: () => _createProfile(
                        context, profilesController, setDialogState),
                  ),
                ],
              ),
            );
          },
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final profilesController = context.watch<ProfilesController>();
    final stateController = context.watch<StateController>();
    final telepathy = context.read<Telepathy>();

    return Container(
      decoration: BoxDecoration(
        color: context.tp.colors.bgApp,
        borderRadius: BorderRadius.circular(5),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.end,
        mainAxisSize: MainAxisSize.min,
        children: [
          Builder(builder: (BuildContext builderContext) {
            bool even = profilesController.profiles.length % 2 == 0;

            Color colorPicker(int index) {
              if (even ? index % 2 == 0 : index % 2 != 0) {
                return builderContext.tp.colors.transparent;
              } else {
                return builderContext.tp.colors.bgPanel;
              }
            }

            return ListView.builder(
                shrinkWrap: true,
                itemCount: profilesController.profiles.length,
                itemBuilder: (BuildContext listContext, int index) {
                  Profile profile =
                      profilesController.profiles.values.elementAt(index);
                  final bool isActive =
                      profilesController.activeProfile == profile.id;

                  return Container(
                    decoration: BoxDecoration(
                      color: colorPicker(index),
                      borderRadius: index == 0
                          ? const BorderRadius.only(
                              topLeft: Radius.circular(5),
                              topRight: Radius.circular(5))
                          : null,
                    ),
                    padding: const EdgeInsets.only(
                        top: 5, bottom: 5, left: 20, right: 10),
                    child: Row(
                      children: [
                        Text(
                          profile.nickname,
                          style: const TextStyle(fontSize: 18),
                        ),
                        const Spacer(),
                        TpButton(
                          label: isActive ? 'Active' : 'Set Active',
                          width: 68,
                          height: 25,
                          onPressed: stateController.blockAudioChanges ||
                                  profilesController.isIdentitySwitchPending ||
                                  isActive
                              ? null
                              : () async {
                                  try {
                                    await profilesController
                                        .switchActiveProfile(
                                      profile.id,
                                      telepathy: telepathy,
                                    );
                                  } catch (error) {
                                    DebugConsole.warn(
                                      'switchActiveProfile failed for '
                                      '${profile.id}: $error; '
                                      'frontend active profile left unchanged',
                                    );
                                  }
                                },
                          disabledColor: isActive &&
                                  (stateController.blockAudioChanges ||
                                      profilesController
                                          .isIdentitySwitchPending)
                              ? listContext.tp.colors.bgRaised
                              : null,
                        ),
                        const SizedBox(width: 10),
                        TpIconButton(
                            tooltip: 'Copy Peer ID',
                            onPressed: () {
                              Clipboard.setData(
                                  ClipboardData(text: profile.peerId));
                            },
                            icon: const TpIcon(
                              TpIcons.copy,
                              semanticLabel: 'Copy Peer ID',
                              size: 26,
                            )),
                        TpIconButton(
                          tooltip: 'Delete Profile',
                          onPressed:
                              (stateController.blockAudioChanges && isActive) ||
                                      profilesController.isIdentitySwitchPending
                                  ? null
                                  : () => _showDeleteDialog(listContext,
                                      profile, profilesController, telepathy),
                          icon: const TpIcon(
                            TpIcons.trash,
                            semanticLabel: 'Delete Profile',
                            size: 26,
                          ),
                        ),
                      ],
                    ),
                  );
                });
          }),
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 5, horizontal: 20),
            child: TpIconButton(
              onPressed: profilesController.isIdentitySwitchPending
                  ? null
                  : () => _showCreateDialog(profilesController),
              density: TpDensity.comfortable,
              icon: const TpIcon(
                TpIcons.plus,
                semanticLabel: 'Create Profile',
                size: 38,
              ),
              tooltip: 'Create Profile',
            ),
          ),
        ],
      ),
    );
  }
}
