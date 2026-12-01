package importphp

import "testing"

// Values made with Laravel's Encrypter and the key below.
const testKey = "base64:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="

func TestDecrypt(t *testing.T) {
	key, err := parseAppKey(testKey)
	if err != nil {
		t.Fatal(err)
	}
	for want, payload := range vectors {
		got, err := decrypt(key, payload)
		if err != nil || got != want {
			t.Errorf("got %q %v, want %q", got, err, want)
		}
	}
	wrong, _ := parseAppKey("base64:AQECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=")
	for _, payload := range vectors {
		if _, err := decrypt(wrong, payload); err == nil {
			t.Error("another key decrypted the value")
		}
	}
	for _, bad := range []string{"", "x", "e30=", "eyJpdiI6IiIsInZhbHVlIjoiIiwibWFjIjoiIn0="} {
		if _, err := decrypt(key, bad); err == nil {
			t.Errorf("%q was accepted", bad)
		}
	}
	for _, bad := range []string{"", "secret", "base64:AA=="} {
		if _, err := parseAppKey(bad); err == nil {
			t.Errorf("%q was accepted", bad)
		}
	}
}

func TestUnserialize(t *testing.T) {
	for in, want := range map[string]string{`s:3:"abc";`: "abc", "plain": "plain", `s:4:"a"b;";`: `a"b;`, `s:9:"abc";`: ""} {
		got, err := unserialize(in)
		if want == "" && err == nil || want != "" && (got != want || err != nil) {
			t.Errorf("%s: %q %v", in, got, err)
		}
	}
}

func TestRegexSupport(t *testing.T) {
	if !validRegex(`^/admin(/|$)`) || validRegex(`(?=x)`) || validRegex(`(a)\1`) {
		t.Error("regex support")
	}
}
