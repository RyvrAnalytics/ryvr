// Package importphp moves an organization from ryvr-php into an empty install.
package importphp

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
)

// parseAppKey reads APP_KEY as Laravel writes it.
func parseAppKey(v string) ([]byte, error) {
	enc, ok := strings.CutPrefix(v, "base64:")
	if !ok {
		return nil, errors.New("the app key must start with base64:")
	}
	key, err := base64.StdEncoding.DecodeString(enc)
	if err != nil || len(key) != 32 {
		return nil, errors.New("the app key must hold 32 bytes")
	}
	return key, nil
}

// decrypt reads a value that Laravel encrypted with AES-256-CBC.
func decrypt(key []byte, payload string) (string, error) {
	raw, err := base64.StdEncoding.DecodeString(payload)
	if err != nil {
		return "", errors.New("not an encrypted value")
	}
	var p struct{ IV, Value, Mac string }
	if err := json.Unmarshal(raw, &p); err != nil {
		return "", errors.New("not an encrypted value")
	}
	h := hmac.New(sha256.New, key)
	h.Write([]byte(p.IV + p.Value))
	mac, err := hex.DecodeString(p.Mac)
	if err != nil || !hmac.Equal(mac, h.Sum(nil)) {
		return "", errors.New("the app key does not match this data")
	}
	iv, e1 := base64.StdEncoding.DecodeString(p.IV)
	data, e2 := base64.StdEncoding.DecodeString(p.Value)
	block, e3 := aes.NewCipher(key)
	if err := errors.Join(e1, e2, e3); err != nil {
		return "", err
	}
	if len(iv) != aes.BlockSize || len(data) == 0 || len(data)%aes.BlockSize != 0 {
		return "", errors.New("the encrypted value is damaged")
	}
	cipher.NewCBCDecrypter(block, iv).CryptBlocks(data, data)
	pad := int(data[len(data)-1])
	if pad == 0 || pad > aes.BlockSize || pad > len(data) {
		return "", errors.New("the encrypted value is damaged")
	}
	return unserialize(string(data[:len(data)-pad]))
}

// unserialize unwraps a serialized PHP string. Values that are not one are returned as they are.
func unserialize(v string) (string, error) {
	rest, ok := strings.CutPrefix(v, "s:")
	if !ok {
		return v, nil
	}
	size, rest, ok := strings.Cut(rest, `:"`)
	n, err := strconv.Atoi(size)
	if !ok || err != nil || len(rest) != n+2 || !strings.HasSuffix(rest, `";`) {
		return "", fmt.Errorf("unexpected value of %d bytes", len(v))
	}
	return rest[:n], nil
}
