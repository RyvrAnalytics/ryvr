package identity

import (
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

const deviceCookie = "ryvr_device"

// rememberDevice marks a browser that proved who it is. Its sign-ins have a limit of their own, so
// strangers who guess at the account cannot lock its owner out. The mark ends with the password.
func (p *Pages) rememberDevice(c *web.Ctx, u User) {
	http.SetCookie(c.W, &http.Cookie{
		Name: deviceCookie, Value: p.store.db.Seal(fmt.Sprintf("device|%d|%s|%s", u.ID, u.Fingerprint(), database.RandomString(16))),
		Path: "/login", Expires: time.Now().AddDate(1, 0, 0), HttpOnly: true, Secure: c.Secure(), SameSite: http.SameSiteLaxMode,
	})
}

// device returns the mark's id when this browser has one for the account, or "".
func (p *Pages) device(c *web.Ctx, u User) string {
	cookie, err := c.Cookie(deviceCookie)
	if err != nil || u.ID == 0 || len(cookie.Value) > 500 {
		return ""
	}
	mark, err := p.store.db.Unseal(cookie.Value)
	if err != nil || !strings.HasPrefix(mark, fmt.Sprintf("device|%d|%s|", u.ID, u.Fingerprint())) {
		return ""
	}
	return database.Digest(mark)
}
