package identity

import (
	"context"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha1"
	"crypto/subtle"
	"database/sql"
	"encoding/base32"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"slices"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"rsc.io/qr"
)

// Time-based codes follow RFC 6238 with the settings every authenticator app supports:
// SHA-1, six digits, 30 seconds.
const totpPeriod = 30

func newTOTPSecret() string {
	b := make([]byte, 20)
	rand.Read(b)
	return base32.StdEncoding.WithPadding(base32.NoPadding).EncodeToString(b)
}

func totpCode(secret string, step int64) string {
	key, err := base32.StdEncoding.WithPadding(base32.NoPadding).DecodeString(secret)
	if err != nil {
		return ""
	}
	var msg [8]byte
	binary.BigEndian.PutUint64(msg[:], uint64(step))
	h := hmac.New(sha1.New, key)
	h.Write(msg[:])
	sum := h.Sum(nil)
	o := sum[len(sum)-1] & 0x0f
	return fmt.Sprintf("%06d", binary.BigEndian.Uint32(sum[o:o+4])&0x7fffffff%1_000_000)
}

// CheckCode accepts the current code and its neighbours, each only once.
func (s *Store) CheckCode(ctx context.Context, u User, code string, now time.Time) (bool, error) {
	code = strings.ReplaceAll(strings.TrimSpace(code), " ", "")
	if u.TOTPSecret == "" || len(code) != 6 {
		return false, nil
	}
	for _, d := range []int64{0, -1, 1} {
		step := now.Unix()/totpPeriod + d
		if subtle.ConstantTimeCompare([]byte(totpCode(u.TOTPSecret, step)), []byte(code)) == 1 {
			return s.UseTOTPStep(ctx, u.ID, step)
		}
	}
	return false, nil
}

// UseRecoveryCode accepts an unused recovery code and replaces it with a new one.
func (s *Store) UseRecoveryCode(ctx context.Context, u User, code string) (bool, error) {
	code = strings.TrimSpace(code)
	var sealed string
	if err := s.db.Row(ctx, "SELECT recovery_codes FROM users WHERE id = ? AND totp_confirmed = 1", u.ID).Scan(&sealed); errors.Is(err, sql.ErrNoRows) {
		return false, nil
	} else if err != nil {
		return false, err
	}
	raw, err := s.db.Unseal(sealed)
	if err != nil || raw == "" {
		return false, err
	}
	var codes []string
	if err := json.Unmarshal([]byte(raw), &codes); err != nil {
		return false, err
	}
	i := slices.IndexFunc(codes, func(c string) bool { return subtle.ConstantTimeCompare([]byte(c), []byte(code)) == 1 })
	if i < 0 {
		return false, nil
	}
	codes[i] = newRecoveryCode()
	// Only if the list is still the one that was read, so a code works once.
	err = s.db.ExecOne(ctx, "UPDATE users SET recovery_codes = ? WHERE id = ? AND recovery_codes = ?", s.db.Seal(database.JSON(codes)), u.ID, sealed)
	if errors.Is(err, database.ErrNotFound) {
		return false, nil
	}
	return err == nil, err
}

func newRecoveryCode() string { return database.RandomString(10) + "-" + database.RandomString(10) }

func newRecoveryCodes() []string {
	out := make([]string, 8)
	for i := range out {
		out[i] = newRecoveryCode()
	}
	return out
}

func totpURL(u User, issuer string) string {
	q := url.Values{"secret": {u.TOTPSecret}, "issuer": {issuer}, "algorithm": {"SHA1"}, "digits": {"6"}, "period": {"30"}}
	return "otpauth://totp/" + url.PathEscape(issuer+":"+u.Email) + "?" + strings.ReplaceAll(q.Encode(), "+", "%20")
}

// qrSVG draws one path, so the page needs no inline styles.
func qrSVG(text string) (string, error) {
	code, err := qr.Encode(text, qr.M)
	if err != nil {
		return "", err
	}
	var b strings.Builder
	const quiet = 4
	size := code.Size + quiet*2
	fmt.Fprintf(&b, `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="192" height="192" shape-rendering="crispEdges"><rect width="%d" height="%d" fill="#fff"/><path fill="#2d3748" d="`, size, size, size, size)
	for y := range code.Size {
		for x := range code.Size {
			if code.Black(x, y) {
				fmt.Fprintf(&b, "M%d %dh1v1h-1z", x+quiet, y+quiet)
			}
		}
	}
	b.WriteString(`"/></svg>`)
	return b.String(), nil
}
