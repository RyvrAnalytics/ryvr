package database

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"io/fs"
	"os"
)

// openKey loads the key that seals secrets RYVR has to read back (two-factor and embed
// secrets). It lives beside the database, so a copy of the database alone does not reveal them.
func openKey(path string) (cipher.AEAD, error) {
	key, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		key = make([]byte, 32)
		rand.Read(key)
		err = os.WriteFile(path, key, 0o600)
	}
	if err != nil {
		return nil, err
	}
	if len(key) != 32 {
		return nil, fmt.Errorf("%s must hold 32 bytes", path)
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCMWithRandomNonce(block)
}

// Seal encrypts a secret RYVR has to read back.
func (db *DB) Seal(plain string) string {
	if plain == "" {
		return ""
	}
	return base64.StdEncoding.EncodeToString(db.seal.Seal(nil, nil, []byte(plain), nil))
}

// Unseal reverses Seal.
func (db *DB) Unseal(v string) (string, error) {
	if v == "" {
		return "", nil
	}
	raw, err := base64.StdEncoding.DecodeString(v)
	if err != nil {
		return "", err
	}
	plain, err := db.seal.Open(nil, nil, raw, nil)
	return string(plain), err
}

// Digest is how random tokens are stored. They have over 190 bits of entropy, so a plain hash is enough.
func Digest(token string) string {
	sum := sha256.Sum256([]byte(token))
	return hex.EncodeToString(sum[:])
}

// Digests are the forms a token may be stored in: Digest, and the one ryvr-php used.
func (db *DB) Digests(token string) (current, legacy string) {
	current = Digest(token)
	if db.legacy == "" {
		return current, current
	}
	h := hmac.New(sha256.New, []byte(db.legacy))
	h.Write([]byte(token))
	return current, hex.EncodeToString(h.Sum(nil))
}

// AcceptLegacyTokens makes tokens moved from ryvr-php work, given its app key.
func (db *DB) AcceptLegacyTokens(ctx context.Context, appKey string) error {
	if err := db.SetSetting(ctx, "legacy_tokens", db.Seal(appKey)); err != nil {
		return err
	}
	db.legacy = appKey
	return nil
}

const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"

// RandomString returns n letters and digits.
func RandomString(n int) string {
	out := make([]byte, 0, n)
	buf := make([]byte, n*2)
	for len(out) < n {
		rand.Read(buf)
		for _, b := range buf {
			// Values past the last full alphabet would make some characters more likely.
			if int(b) < 256/len(alphabet)*len(alphabet) && len(out) < n {
				out = append(out, alphabet[int(b)%len(alphabet)])
			}
		}
	}
	return string(out)
}
