package identity

import (
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
	"github.com/go-webauthn/webauthn/protocol"
	"github.com/go-webauthn/webauthn/webauthn"
)

func (p *Pages) profile(c *web.Ctx, _ User) error {
	return c.Render("settings/Profile", web.Props{"mustVerifyEmail": false, "status": nil})
}

func (p *Pages) saveProfile(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	name, email := f.Required("name", 100), readEmail(f)
	if err := f.Err(); err != nil {
		return err
	}
	// The address can reset the password, so changing it asks for the password.
	moved := email != strings.ToLower(u.Email)
	if moved {
		if err := p.verify(u, f.Raw("current_password"), "current_password"); err != nil {
			return err
		}
	}
	if err := p.store.UpdateProfile(c.Context(), u.ID, name, email); errors.Is(err, ErrTaken) {
		return web.Errors{"email": "This address already has an account."}
	} else if err != nil {
		return err
	}
	if moved && p.mail.Enabled() {
		p.notify(u.Email, "Your RYVR email address was changed", "The email address of your RYVR account was changed to "+email+". If this was not you, ask an owner for help now.\n")
	}
	c.Session.Toast("Profile updated.")
	return c.Redirect("/settings/profile")
}

func (p *Pages) deleteAccount(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if err := p.verify(u, f.Raw("password"), "password"); err != nil {
		return err
	}
	if err := p.store.DeleteUser(c.Context(), u.ID); errors.Is(err, ErrLastOwner) {
		return web.Errors{"password": "You are the only owner. Make someone else an owner first."}
	} else if err != nil {
		return err
	}
	if err := c.SignOut(); err != nil {
		return err
	}
	return c.Redirect("/login")
}

func (p *Pages) savePassword(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if err := p.verify(u, f.Raw("current_password"), "current_password"); err != nil {
		return err
	}
	password := readPassword(f)
	if err := f.Err(); err != nil {
		return err
	}
	if err := p.store.SetPassword(c.Context(), u.ID, password, c.Session.Token); err != nil {
		return err
	}
	if u, err = p.store.User(c.Context(), u.ID); err != nil {
		return err
	}
	p.rememberDevice(c, u)
	c.Session.Toast("Password updated. Other devices were signed out.")
	return c.Redirect("/settings/security")
}

func (p *Pages) security(c *web.Ctx, u User) error {
	keys, err := p.store.Passkeys(c.Context(), u.ID)
	if err != nil {
		return err
	}
	list := []web.Props{}
	for _, k := range keys {
		used := any(nil)
		if k.LastUsedAt != nil {
			used = ago(*k.LastUsedAt)
		}
		list = append(list, web.Props{"id": k.ID, "name": k.Name, "authenticator": nil, "created_at_diff": ago(k.CreatedAt), "last_used_at_diff": used})
	}
	return c.Render("settings/Security", web.Props{
		"canManageTwoFactor": true, "canManagePasskeys": true, "passkeys": list, "passwordRules": passwordRules,
		"twoFactorEnabled": u.TOTPConfirmed, "requiresConfirmation": true,
	})
}

func ago(t time.Time) string {
	d := time.Since(t)
	for _, u := range []struct {
		size time.Duration
		name string
	}{{365 * 24 * time.Hour, "year"}, {30 * 24 * time.Hour, "month"}, {24 * time.Hour, "day"}, {time.Hour, "hour"}, {time.Minute, "minute"}} {
		if n := int(d / u.size); n == 1 {
			return "1 " + u.name + " ago"
		} else if n > 1 {
			return strconv.Itoa(n) + " " + u.name + "s ago"
		}
	}
	return "just now"
}

func (p *Pages) enableTOTP(c *web.Ctx, u User) error {
	// Starting again must not disable a working second factor.
	if u.TOTPConfirmed {
		return c.Back()
	}
	if err := p.store.SetTOTP(c.Context(), u.ID, newTOTPSecret(), false, newRecoveryCodes()); err != nil {
		return err
	}
	return c.Back()
}

func (p *Pages) disableTOTP(c *web.Ctx, u User) error {
	if err := p.store.SetTOTP(c.Context(), u.ID, "", false, nil); err != nil {
		return err
	}
	c.Session.Toast("Two-factor authentication is off.")
	return c.Back()
}

func (p *Pages) confirmTOTP(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if !p.limiter.Allow(fmt.Sprintf("totp|%d", u.ID), 5) {
		return web.Errors{"code": "Too many attempts. Try again in a minute."}
	}
	ok, err := p.store.CheckCode(c.Context(), u, f.Text("code"), time.Now())
	if err != nil {
		return err
	}
	if !ok {
		return web.Errors{"code": "The code was not correct."}
	}
	if err := p.store.SetTOTP(c.Context(), u.ID, u.TOTPSecret, true, u.RecoveryCodes); err != nil {
		return err
	}
	c.Session.Toast("Two-factor authentication is on.")
	return c.Back()
}

func (p *Pages) qrCode(c *web.Ctx, u User) error {
	if u.TOTPSecret == "" || u.TOTPConfirmed {
		return web.NotFound
	}
	link := totpURL(u, "RYVR")
	svg, err := qrSVG(link)
	if err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"svg": svg, "url": link})
}

func (p *Pages) secretKey(c *web.Ctx, u User) error {
	if u.TOTPSecret == "" || u.TOTPConfirmed {
		return web.NotFound
	}
	return c.JSON(http.StatusOK, web.Props{"secretKey": u.TOTPSecret})
}

func (p *Pages) recoveryCodes(c *web.Ctx, u User) error {
	codes := u.RecoveryCodes
	if codes == nil {
		codes = []string{}
	}
	return c.JSON(http.StatusOK, codes)
}

func (p *Pages) newRecoveryCodes(c *web.Ctx, u User) error {
	if !u.TOTPConfirmed {
		return web.NotFound
	}
	if err := p.store.SetTOTP(c.Context(), u.ID, u.TOTPSecret, true, newRecoveryCodes()); err != nil {
		return err
	}
	c.Session.Toast("New recovery codes created.")
	return c.Back()
}

// passkeyUser is how the WebAuthn library sees a user.
type passkeyUser struct {
	User
	credentials []webauthn.Credential
}

func (u passkeyUser) WebAuthnID() []byte                         { return []byte(strconv.FormatInt(u.ID, 10)) }
func (u passkeyUser) WebAuthnName() string                       { return u.Email }
func (u passkeyUser) WebAuthnDisplayName() string                { return u.Name }
func (u passkeyUser) WebAuthnCredentials() []webauthn.Credential { return u.credentials }

func (p *Pages) passkeyUser(c *web.Ctx, u User) (passkeyUser, error) {
	keys, err := p.store.Passkeys(c.Context(), u.ID)
	if err != nil {
		return passkeyUser{}, err
	}
	out := passkeyUser{User: u}
	for _, k := range keys {
		var cred webauthn.Credential
		if err := json.Unmarshal([]byte(k.Credential), &cred); err != nil {
			return out, err
		}
		out.credentials = append(out.credentials, cred)
	}
	return out, nil
}

func (p *Pages) webauthn(c *web.Ctx) (*webauthn.WebAuthn, error) {
	u, err := url.Parse(c.BaseURL())
	if err != nil {
		return nil, err
	}
	return webauthn.New(&webauthn.Config{RPID: u.Hostname(), RPDisplayName: p.install(c), RPOrigins: []string{c.BaseURL()}})
}

// sendOptions keeps the challenge in the session and answers with what the browser needs.
func sendOptions(c *web.Ctx, options any, data *webauthn.SessionData) error {
	raw, err := json.Marshal(data)
	if err != nil {
		return err
	}
	c.Session.SetValue("webauthn", string(raw))
	if err := c.SaveSession(); err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"options": options})
}

// takeChallenge returns the stored challenge once.
func takeChallenge(c *web.Ctx) (webauthn.SessionData, error) {
	var data webauthn.SessionData
	raw := c.Session.Value("webauthn")
	if raw == "" {
		return data, web.Status{Code: http.StatusUnprocessableEntity, Message: "The passkey request expired. Try again."}
	}
	c.Session.SetValue("webauthn", "")
	return data, json.Unmarshal([]byte(raw), &data)
}

type passkeyBody struct {
	Name       string          `json:"name"`
	Credential json.RawMessage `json:"credential"`
}

func readPasskey(c *web.Ctx) (passkeyBody, error) {
	var b passkeyBody
	if json.NewDecoder(http.MaxBytesReader(c.W, c.Body, 1<<16)).Decode(&b) != nil || len(b.Credential) == 0 {
		return b, web.Status{Code: http.StatusBadRequest, Message: "The request could not be read."}
	}
	return b, nil
}

var errPasskey = web.Status{Code: http.StatusUnprocessableEntity, Message: "The passkey could not be verified."}

func (p *Pages) passkeyOptions(c *web.Ctx, u User) error {
	wa, err := p.webauthn(c)
	if err != nil {
		return err
	}
	pu, err := p.passkeyUser(c, u)
	if err != nil {
		return err
	}
	exclude := []protocol.CredentialDescriptor{}
	for _, cred := range pu.credentials {
		exclude = append(exclude, cred.Descriptor())
	}
	creation, data, err := wa.BeginRegistration(pu, webauthn.WithExclusions(exclude),
		webauthn.WithResidentKeyRequirement(protocol.ResidentKeyRequirementRequired),
		webauthn.WithAuthenticatorSelection(protocol.AuthenticatorSelection{ResidentKey: protocol.ResidentKeyRequirementRequired, UserVerification: protocol.VerificationRequired}))
	if err != nil {
		return err
	}
	return sendOptions(c, creation.Response, data)
}

func (p *Pages) addPasskey(c *web.Ctx, u User) error {
	body, err := readPasskey(c)
	if err != nil {
		return err
	}
	data, err := takeChallenge(c)
	if err != nil {
		return err
	}
	wa, err := p.webauthn(c)
	if err != nil {
		return err
	}
	pu, err := p.passkeyUser(c, u)
	if err != nil {
		return err
	}
	parsed, err := protocol.ParseCredentialCreationResponseBytes(body.Credential)
	if err != nil {
		return errPasskey
	}
	cred, err := wa.CreateCredential(pu, data, parsed)
	if err != nil {
		return errPasskey
	}
	raw, err := json.Marshal(cred)
	if err != nil {
		return err
	}
	name := body.Name
	if r := []rune(name); len(r) == 0 || len(r) > 100 {
		return web.Errors{"name": "Give the passkey a name of at most 100 characters."}
	}
	if err := p.store.AddPasskey(c.Context(), u.ID, name, base64.RawURLEncoding.EncodeToString(cred.ID), string(raw)); errors.Is(err, ErrTaken) {
		return web.Errors{"name": "This passkey is already registered."}
	} else if err != nil {
		return err
	}
	c.Session.Toast("Passkey added.")
	if err := c.SaveSession(); err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"ok": true})
}

func (p *Pages) deletePasskey(c *web.Ctx, u User) error {
	if err := p.store.DeletePasskey(c.Context(), u.ID, c.PathValue("id")); errors.Is(err, database.ErrNotFound) {
		return web.NotFound
	} else if err != nil {
		return err
	}
	c.Session.Toast("Passkey removed.")
	return c.Back()
}

func (p *Pages) passkeyLoginOptions(c *web.Ctx) error {
	if !p.limiter.Allow("options|"+c.ClientNetwork(), 30) {
		return errTooMany
	}
	wa, err := p.webauthn(c)
	if err != nil {
		return err
	}
	assertion, data, err := wa.BeginDiscoverableLogin(webauthn.WithUserVerification(protocol.VerificationRequired))
	if err != nil {
		return err
	}
	return sendOptions(c, assertion.Response, data)
}

// verifyPasskey returns the user a passkey belongs to.
func (p *Pages) verifyPasskey(c *web.Ctx) (User, error) {
	if !p.limiter.Allow("passkey|"+c.ClientNetwork(), 10) {
		return User{}, web.Status{Code: http.StatusTooManyRequests, Message: "Too many attempts. Try again in a minute."}
	}
	body, err := readPasskey(c)
	if err != nil {
		return User{}, err
	}
	data, err := takeChallenge(c)
	if err != nil {
		return User{}, err
	}
	wa, err := p.webauthn(c)
	if err != nil {
		return User{}, err
	}
	parsed, err := protocol.ParseCredentialRequestResponseBytes(body.Credential)
	if err != nil {
		return User{}, errPasskey
	}
	var found User
	cred, err := wa.ValidateDiscoverableLogin(func(_, handle []byte) (webauthn.User, error) {
		id, err := strconv.ParseInt(string(handle), 10, 64)
		if err != nil {
			return nil, err
		}
		if found, err = p.store.User(c.Context(), id); err != nil {
			return nil, err
		}
		return p.passkeyUser(c, found)
	}, data, parsed)
	// A counter that goes backwards means the key may have been copied.
	if err != nil || cred.Authenticator.CloneWarning {
		return User{}, errPasskey
	}
	raw, err := json.Marshal(cred)
	if err != nil {
		return User{}, err
	}
	return found, p.store.UsePasskey(c.Context(), found.ID, base64.RawURLEncoding.EncodeToString(cred.ID), string(raw))
}

// A passkey proves both possession and the person, so it needs no second factor.
func (p *Pages) passkeyLogin(c *web.Ctx) error {
	u, err := p.verifyPasskey(c)
	if err != nil {
		return err
	}
	to := c.Intended("/sites")
	if err := c.SignIn(u.ID, u.Fingerprint(), false); err != nil {
		return err
	}
	confirm(c)
	p.rememberDevice(c, u)
	if err := c.SaveSession(); err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"redirect": to})
}

func (p *Pages) passkeyConfirmOptions(c *web.Ctx, _ User) error { return p.passkeyLoginOptions(c) }

func (p *Pages) passkeyConfirm(c *web.Ctx, u User) error {
	found, err := p.verifyPasskey(c)
	if err != nil {
		return err
	}
	if found.ID != u.ID {
		return errPasskey
	}
	confirm(c)
	to := c.Intended("/settings/security")
	if err := c.SaveSession(); err != nil {
		return err
	}
	return c.JSON(http.StatusOK, web.Props{"redirect": to})
}
