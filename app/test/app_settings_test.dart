import 'package:flutter_test/flutter_test.dart';
import 'package:home_command/settings/app_settings.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  test(
    'the paired hub is unset until paired, then survives a restart',
    () async {
      SharedPreferences.setMockInitialValues({});
      final settings = await AppSettings.open();
      expect(settings.hasHub, isFalse);

      var changes = 0;
      settings.addListener(() => changes++);
      settings.setPairedHub(
        name: 'hub',
        address: '192.168.1.10:8443',
        pin: 'p',
      );
      expect(settings.hasHub, isTrue);
      expect(changes, 1);

      // The same hub again changes nothing.
      settings.setPairedHub(
        name: 'hub',
        address: '192.168.1.10:8443',
        pin: 'p',
      );
      expect(changes, 1);

      // What the next launch sees.
      final next = await AppSettings.open();
      expect(next.hubName, 'hub');
      expect(next.hubAddress, '192.168.1.10:8443');
      expect(next.hubPin, 'p');
    },
  );

  test('an address saved before pairing existed is no hub', () async {
    SharedPreferences.setMockInitialValues({'hubAddress': '192.168.1.10:8080'});
    expect((await AppSettings.open()).hasHub, isFalse);
  });
}
