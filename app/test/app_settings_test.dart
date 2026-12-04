import 'package:flutter_test/flutter_test.dart';
import 'package:home_command/settings/app_settings.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  test('the hub address is unset until set, then survives a restart', () async {
    SharedPreferences.setMockInitialValues({});
    final settings = await AppSettings.open();
    expect(settings.hubAddress, isNull);

    var changes = 0;
    settings.addListener(() => changes++);
    settings.setHubAddress('  192.168.1.10:8080 ');
    expect(settings.hubAddress, '192.168.1.10:8080');
    expect(changes, 1);

    // The same address, or a blank one, changes nothing.
    settings.setHubAddress('192.168.1.10:8080');
    settings.setHubAddress('   ');
    expect(changes, 1);

    // What the next launch sees.
    expect((await AppSettings.open()).hubAddress, '192.168.1.10:8080');
  });
}
