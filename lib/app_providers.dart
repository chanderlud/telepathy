import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/player.dart';

/// The providers of the real app, mock mode and the widget tests, so an entry
/// point that lacks one of them does not compile.
List<SingleChildWidget> appProviders({
  required ProfilesController profilesController,
  required AudioSettingsController audioSettingsController,
  required NetworkSettingsController networkSettingsController,
  required PreferencesController preferencesController,
  required InterfaceController interfaceController,
  required StateController stateController,
  required StatisticsController statisticsController,
  required ChatStateController chatStateController,
  required AudioDevices audioDevices,
  required Telepathy telepathy,
  required SoundPlayer soundPlayer,
  required Overlay overlay,
}) =>
    <SingleChildWidget>[
      ChangeNotifierProvider<ProfilesController>.value(
          value: profilesController),
      ChangeNotifierProvider<AudioSettingsController>.value(
          value: audioSettingsController),
      ChangeNotifierProvider<NetworkSettingsController>.value(
          value: networkSettingsController),
      ChangeNotifierProvider<PreferencesController>.value(
          value: preferencesController),
      ChangeNotifierProvider<InterfaceController>.value(
          value: interfaceController),
      ChangeNotifierProvider<StateController>.value(value: stateController),
      ChangeNotifierProvider<StatisticsController>.value(
          value: statisticsController),
      ChangeNotifierProvider<ChatStateController>.value(
          value: chatStateController),
      ChangeNotifierProvider<AudioDevices>.value(value: audioDevices),
      Provider<Telepathy>.value(value: telepathy),
      Provider<SoundPlayer>.value(value: soundPlayer),
      Provider<Overlay>.value(value: overlay),
    ];
