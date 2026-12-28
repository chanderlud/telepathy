import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/frontend_errors.dart';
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

  /// The dialog has closed by the time storage answers, so a failure is
  /// reported on the page.
  Future<void> _create(
      ProfilesController profilesController, String profileName) async {
    try {
      await profilesController.createProfile(profileName);
    } catch (error) {
      DebugConsole.warn(
          'create of profile "$profileName" failed: ${errorText(error)}');
      if (mounted) {
        TpToast.show(
          context,
          'Could not create profile. Please try again.',
          duration: const Duration(seconds: 4),
        );
      }
    }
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

    unawaited(_create(profilesController, profileName));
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
    // Kept per confirmation, so one opened while an earlier delete is still
    // in flight starts clean.
    bool deleting = false;
    String? deleteError;

    unawaited(showTpDialog<void>(
      context: context,
      builder: (BuildContext dialogContext) {
        return StatefulBuilder(
            builder: (BuildContext dialogContext, StateSetter setDialogState) {
          // Storage can answer after this confirmation was dismissed or
          // covered, so a finished delete closes exactly this route.
          final ModalRoute<Object?>? route = ModalRoute.of(dialogContext);

          Future<void> delete() async {
            if (deleting) {
              return;
            }
            setDialogState(() {
              deleting = true;
            });
            try {
              await profilesController.removeProfile(
                profile.id,
                telepathy: telepathy,
              );
            } catch (error) {
              DebugConsole.warn(
                'delete of profile ${profile.id} failed: ${errorText(error)}',
              );
              if (profilesController.profiles.containsKey(profile.id)) {
                // Nothing was deleted. The confirmation stays open for
                // another try, unless it was dismissed in the meantime.
                if (dialogContext.mounted) {
                  setDialogState(() {
                    deleting = false;
                    deleteError = 'Could not delete profile. Please try again.';
                  });
                }
                return;
              }
              if (mounted) {
                TpToast.show(
                  this.context,
                  'Profile deleted. Cleanup will retry at next startup.',
                  duration: const Duration(seconds: 4),
                );
              }
            }
            _closeRoute(route);
          }

          return TpDialog(
            title: const Text('Delete Profile'),
            content: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Text('Are you sure you want to delete this profile?'),
                if (deleteError != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 12),
                    child: Text(
                      deleteError!,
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
                onPressed:
                    deleting || profilesController.isIdentitySwitchPending
                        ? null
                        : delete,
              ),
            ],
          );
        });
      },
    ));
  }

  void _showCreateDialog(ProfilesController profilesController) {
    _profileNameError = null;
    unawaited(showTpDialog<void>(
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
                // TpTextField reports no intrinsic width, so the dialog cannot
                // size itself to its content.
                width: 336,
                content: TpTextField(
                  label: 'Name',
                  errorText: _profileNameError,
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
    ));
  }

  @override
  Widget build(BuildContext context) {
    final profilesController = context.watch<ProfilesController>();
    final stateController = context.watch<StateController>();
    final telepathy = context.read<Telepathy>();

    return Container(
      // Clipped so the striped rows follow the rounded corners.
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: context.tp.colors.bgPanel,
        borderRadius: BorderRadius.circular(context.tp.radii.lg),
        border: Border.all(color: context.tp.colors.borderSubtle),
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
                return builderContext.tp.colors.bgRaised;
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
                    ),
                    padding: const EdgeInsets.only(
                        top: 5, bottom: 5, left: 20, right: 10),
                    child: Row(
                      children: [
                        Expanded(
                          child: Text(
                            profile.nickname,
                            style: const TextStyle(fontSize: 18),
                            overflow: TextOverflow.ellipsis,
                            maxLines: 1,
                          ),
                        ),
                        const SizedBox(width: 10),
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
                                      '${profile.id}: ${errorText(error)}; '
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
                              unawaited(Clipboard.setData(
                                  ClipboardData(text: profile.peerId)));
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

/// Closes [route] even when another route covers it, and does nothing when it
/// was already dismissed.
void _closeRoute(ModalRoute<Object?>? route) {
  if (route == null || !route.isActive) {
    return;
  }
  final NavigatorState navigator = route.navigator!;
  if (route.isCurrent) {
    navigator.pop();
  } else {
    navigator.removeRoute(route);
  }
}
