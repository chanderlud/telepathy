import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/screens/settings/sections/profiles.dart';

import '../../../../support/control_finders.dart';
import 'support/profiles_page.dart';

void main() {
  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('pressing Enter in create dialog creates a profile',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Keyboard Profile');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(find.text('Create Profile'), findsNothing);
    expect(find.text('Keyboard Profile'), findsOneWidget);
    expect(profilesController.createdNames, <String>['Keyboard Profile']);
  });

  testWidgets('Create button rejects empty profile names',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pumpAndSettle();

    expect(find.text('Profile name is required.'), findsOneWidget);
    expect(profilesController.createdNames, isEmpty);

    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.pump();
    expect(find.text('Profile name is required.'), findsNothing,
        reason: 'typing a name clears the error');
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pumpAndSettle();
    expect(profilesController.createdNames, <String>['Zoë’s Laptop']);
  });

  testWidgets('create dialog rejects duplicate profile names',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()..addProfile('Existing');

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'existing');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(
      find.text('A profile named "existing" already exists.'),
      findsOneWidget,
    );
    expect(profilesController.createdNames, isEmpty);
  });

  testWidgets('a name that differs in case or outer spaces is a duplicate',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile(' Existing ');

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), '  EXISTING ');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(
      find.text('A profile named "EXISTING" already exists.'),
      findsOneWidget,
    );

    await tester.enterText(find.byType(EditableText), '   ');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Profile name is required.'), findsOneWidget);
    expect(profilesController.createdNames, isEmpty);
  });

  testWidgets('a profile that cannot be saved is reported',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Alpha')
      ..createError = StateError('the keyring is locked');

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));

    expect(find.text('Could not create profile. Please try again.'),
        findsOneWidget);
    expect(find.text('Zoë’s Laptop'), findsNothing);
    expect(profilesController.profiles, hasLength(1));

    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(
        find.text('Could not create profile. Please try again.'), findsNothing);
  });

  testWidgets('Escape dismisses the create dialog without creating a profile',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    expect(find.text('Create Profile'), findsNothing);
    expect(profilesController.createdNames, isEmpty);
  });

  testWidgets('the create dialog still works after its page closed',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();
    final Route<void> page =
        await tester.pushProfileSettingsPage(profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');

    page.navigator!.removeRoute(page);
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pumpAndSettle();

    expect(profilesController.createdNames, <String>['Zoë’s Laptop']);
    expect(find.text('Create Profile'), findsNothing);
  });

  testWidgets('a second Enter while the create dialog closes does nothing',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();
    await tester.pushProfileSettingsPage(profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pump(const Duration(milliseconds: 20));
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(profilesController.createdNames, <String>['Zoë’s Laptop']);
    expect(find.byType(ProfileSettings), findsOneWidget,
        reason: 'the page below the dialog stays open');
  });

  testWidgets('the create dialog opens empty after one that was dismissed',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();
    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    await tester.openCreateProfileDialog();

    expect(
        tester.widget<EditableText>(find.byType(EditableText)).controller.text,
        isEmpty);
  });
}
