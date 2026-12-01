package identity

import (
	"errors"
	"fmt"
	"log/slog"
	"strconv"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"github.com/RyvrAnalytics/ryvr/platform/web"
)

// Mailer sends account email. Without one, links are shown or printed instead.
type Mailer interface {
	Enabled() bool
	Send(to, subject, body string) error
}

// Pages are the sign-in, account and member pages.
type Pages struct {
	store   *Store
	gate    *Gate
	mail    Mailer
	limiter *web.Limiter
	// install names the install in emails and authenticator apps.
	install func(*web.Ctx) string
}

func NewPages(store *Store, gate *Gate, mail Mailer, install func(*web.Ctx) string) *Pages {
	return &Pages{store: store, gate: gate, mail: mail, limiter: web.NewLimiter(), install: install}
}

func (p *Pages) Routes(r web.Router) {
	r.Page("GET /login", p.gate.Guest(p.login))
	r.Page("POST /login", p.gate.Guest(p.signIn))
	r.Page("POST /logout", p.signOut)
	r.Page("GET /register", p.gate.Guest(p.register))
	r.Page("POST /register", p.gate.Guest(p.createAccount))
	r.Page("GET /two-factor-challenge", p.gate.Guest(p.challenge))
	r.Page("POST /two-factor-challenge", p.gate.Guest(p.answerChallenge))
	r.Page("GET /forgot-password", p.gate.Guest(p.forgot))
	r.Page("POST /forgot-password", p.gate.Guest(p.sendReset))
	r.Page("GET /reset-password/{token}", p.gate.Guest(p.reset))
	r.Page("POST /reset-password", p.gate.Guest(p.saveReset))
	r.Page("GET /user/confirm-password", p.gate.SignedIn(p.confirmPassword))
	r.Page("POST /user/confirm-password", p.gate.SignedIn(p.checkPassword))

	r.Page("GET /settings/profile", p.gate.SignedIn(p.profile))
	r.Page("PATCH /settings/profile", p.gate.SignedIn(p.saveProfile))
	r.Page("DELETE /settings/profile", p.gate.SignedIn(p.deleteAccount))
	r.Page("GET /settings/appearance", p.gate.SignedIn(func(c *web.Ctx, _ User) error { return c.Render("settings/Appearance", nil) }))
	r.Page("GET /settings/security", p.gate.Confirmed(p.security))
	r.Page("PUT /settings/password", p.gate.SignedIn(p.savePassword))
	r.Page("POST /user/two-factor-authentication", p.gate.Confirmed(p.enableTOTP))
	r.Page("DELETE /user/two-factor-authentication", p.gate.Confirmed(p.disableTOTP))
	r.Page("POST /user/confirmed-two-factor-authentication", p.gate.Confirmed(p.confirmTOTP))
	r.Page("GET /user/two-factor-qr-code", p.gate.Confirmed(p.qrCode))
	r.Page("GET /user/two-factor-secret-key", p.gate.Confirmed(p.secretKey))
	r.Page("GET /user/two-factor-recovery-codes", p.gate.Confirmed(p.recoveryCodes))
	r.Page("POST /user/two-factor-recovery-codes", p.gate.Confirmed(p.newRecoveryCodes))

	r.Page("GET /passkeys/login/options", p.gate.Guest(p.passkeyLoginOptions))
	r.Page("POST /passkeys/login", p.gate.Guest(p.passkeyLogin))
	r.Page("GET /passkeys/confirm/options", p.gate.SignedIn(p.passkeyConfirmOptions))
	r.Page("POST /passkeys/confirm", p.gate.SignedIn(p.passkeyConfirm))
	r.Page("GET /user/passkeys/options", p.gate.Confirmed(p.passkeyOptions))
	r.Page("POST /user/passkeys", p.gate.Confirmed(p.addPasskey))
	r.Page("DELETE /user/passkeys/{id}", p.gate.Confirmed(p.deletePasskey))

	r.Page("GET /workspace/members", p.gate.SignedIn(p.members))
	r.Page("POST /workspace/members/invite", p.gate.Can(ManageMembers, p.invite))
	r.Page("PUT /workspace/members/{id}", p.gate.Can(ManageMembers, p.setRole))
	r.Page("DELETE /workspace/members/{id}", p.gate.SignedIn(p.removeMember))
	r.Page("DELETE /workspace/invitations/{id}", p.gate.Can(ManageMembers, p.revokeInvitation))
	r.Page("GET /invitations/{token}", p.showInvitation)
}

var errTooMany = web.Status{Code: 429, Message: "Too many requests. Try again in a minute."}

const badCredentials = "These credentials do not match our records."

func (p *Pages) login(c *web.Ctx) error {
	any, err := p.store.HasUsers(c.Context())
	if err != nil {
		return err
	}
	if !any {
		return c.Redirect("/register")
	}
	status := c.Session.TakeStatus()
	if status == nil && c.URL.Query().Has("expired") {
		status = "That reset link has expired. Ask for a new one."
	}
	return c.Render("auth/Login", web.Props{"canResetPassword": p.mail.Enabled(), "status": status})
}

func (p *Pages) signIn(c *web.Ctx) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	email := f.Text("email")
	byPair, byIP := "login|"+strings.ToLower(email)+"|"+c.ClientNetwork(), "login|"+c.ClientNetwork()
	if !p.limiter.Allow(byIP, 30) {
		return errTooMany
	}
	u, err := p.store.UserByEmail(c.Context(), email)
	if err != nil && !errors.Is(err, database.ErrNotFound) {
		return err
	}
	// Attempts are counted before the slow password check, so parallel guesses count too. The
	// account limit holds across addresses, except for browsers that signed in before.
	byAccount := "login|" + strings.ToLower(email)
	allowed := false
	if device := p.device(c, u); device != "" {
		allowed = p.limiter.Allow("device|"+device, 5)
	} else {
		allowed = p.limiter.Allow(byPair, 5) && p.limiter.Allow(byAccount, 20)
	}
	if !allowed {
		return web.Errors{"email": "Too many sign-in attempts. Try again in a minute."}
	}
	if !u.CheckPassword(f.Raw("password")) {
		return web.Errors{"email": badCredentials}
	}
	p.limiter.Reset(byPair)
	p.limiter.Reset(byAccount)
	if u.TOTPConfirmed {
		c.Session.SetValue("challenge", fmt.Sprintf("%d|%t|%d|%s", u.ID, f.Bool("remember"), time.Now().Add(10*time.Minute).Unix(), u.Fingerprint()))
		return c.Redirect("/two-factor-challenge")
	}
	return p.finishSignIn(c, u, f.Bool("remember"))
}

func (p *Pages) finishSignIn(c *web.Ctx, u User, remember bool) error {
	to := c.Intended("/sites")
	if err := c.SignIn(u.ID, u.Fingerprint(), remember); err != nil {
		return err
	}
	confirm(c)
	p.rememberDevice(c, u)
	return c.Redirect(to)
}

func (p *Pages) signOut(c *web.Ctx) error {
	if err := c.SignOut(); err != nil {
		return err
	}
	return c.Redirect("/login")
}

// challenged is the user who gave a correct password and still owes a code.
func (p *Pages) challenged(c *web.Ctx) (u User, remember bool, err error) {
	parts := strings.Split(c.Session.Value("challenge"), "|")
	if len(parts) != 4 {
		return u, false, database.ErrNotFound
	}
	id, _ := strconv.ParseInt(parts[0], 10, 64)
	until, _ := strconv.ParseInt(parts[2], 10, 64)
	if time.Now().Unix() > until {
		return u, false, database.ErrNotFound
	}
	u, err = p.store.User(c.Context(), id)
	if err == nil && u.Fingerprint() != parts[3] {
		err = database.ErrNotFound // The password changed meanwhile.
	}
	return u, parts[1] == "true", err
}

func (p *Pages) challenge(c *web.Ctx) error {
	if _, _, err := p.challenged(c); errors.Is(err, database.ErrNotFound) {
		return c.Redirect("/login")
	} else if err != nil {
		return err
	}
	return c.Render("auth/TwoFactorChallenge", nil)
}

func (p *Pages) answerChallenge(c *web.Ctx) error {
	u, remember, err := p.challenged(c)
	if errors.Is(err, database.ErrNotFound) {
		return c.Redirect("/login")
	}
	if err != nil {
		return err
	}
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	field, ok := "code", false
	if !p.limiter.Allow(fmt.Sprintf("totp|%d", u.ID), 5) {
		return web.Errors{"code": "Too many attempts. Try again in a minute."}
	}
	if wait := time.Until(u.TOTPLockedUntil); wait > 0 {
		return web.Errors{"code": fmt.Sprintf("Too many wrong codes. Try again in %d minutes.", int(wait.Minutes())+1)}
	}
	if code := f.Text("recovery_code"); code != "" {
		field = "recovery_code"
		ok, err = p.store.UseRecoveryCode(c.Context(), u, code)
	} else {
		ok, err = p.store.CheckCode(c.Context(), u, f.Text("code"), time.Now())
	}
	if err != nil {
		return err
	}
	failures, e := p.store.RecordCode(c.Context(), u.ID, ok, time.Now())
	if e != nil {
		return e
	}
	if failures == lockAfter && p.mail.Enabled() {
		p.notify(u.Email, "Wrong two-factor codes on your RYVR account", "Someone who knows your password entered several wrong two-factor codes. If this was not you, change your password now.\n")
	}
	if !ok {
		return web.Errors{field: "The code was not correct."}
	}
	return p.finishSignIn(c, u, remember)
}

// notify sends in the background, so the answer does not wait for the mail server.
func (p *Pages) notify(to, subject, body string) {
	go func() {
		if err := p.mail.Send(to, subject, body); err != nil {
			slog.Error("email not sent", "subject", subject, "error", err)
		}
	}()
}

const passwordRules = "minlength: 12; maxlength: 72;"

// pendingInvitation is the invitation the visitor opened before creating an account.
func (p *Pages) pendingInvitation(c *web.Ctx) (*Invitation, error) {
	token := c.Session.Value("invitation")
	if token == "" {
		return nil, nil
	}
	i, err := p.store.Invitation(c.Context(), token)
	if errors.Is(err, database.ErrNotFound) {
		return nil, nil
	}
	return &i, err
}

func (p *Pages) register(c *web.Ctx) error {
	any, err := p.store.HasUsers(c.Context())
	if err != nil {
		return err
	}
	invited, err := p.pendingInvitation(c)
	if err != nil {
		return err
	}
	props := web.Props{"passwordRules": passwordRules, "registrationOpen": !any || invited != nil, "invitedEmail": nil}
	if invited != nil {
		props["invitedEmail"] = invited.Email
	}
	return c.Render("auth/Register", props)
}

func (p *Pages) createAccount(c *web.Ctx) error {
	if !p.limiter.Allow("register|"+c.ClientNetwork(), 20) {
		return errTooMany
	}
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	name, email, password := f.Required("name", 100), readEmail(f), readPassword(f)
	if err := f.Err(); err != nil {
		return err
	}
	invited, err := p.pendingInvitation(c)
	if err != nil {
		return err
	}
	var u User
	if invited != nil {
		if strings.ToLower(invited.Email) != email {
			return web.Errors{"email": "Use the address the invitation was sent to."}
		}
		if u, err = p.store.Accept(c.Context(), *invited, name, email, password); errors.Is(err, database.ErrNotFound) {
			return web.Errors{"email": "This invitation is no longer valid."}
		}
	} else if any, e := p.store.HasUsers(c.Context()); e != nil {
		return e
	} else if any {
		// Checked again when the account is added; this only avoids hashing for nothing.
		return web.Errors{"email": "Sign-ups are closed. Ask an admin for an invitation."}
	} else if u, err = p.store.AddFirstOwner(c.Context(), name, email, password); errors.Is(err, database.ErrNotFound) {
		return web.Errors{"email": "Sign-ups are closed. Ask an admin for an invitation."}
	}
	if errors.Is(err, ErrTaken) {
		return web.Errors{"email": "This address already has an account. Sign in instead."}
	}
	if err != nil {
		return err
	}
	return p.finishSignIn(c, u, false)
}

func readEmail(f *web.Form) string {
	email := CleanEmail(f.Text("email"))
	if email == "" {
		f.Fail("email", "Enter a valid email address.")
	}
	return email
}

func readPassword(f *web.Form) string {
	password := f.Raw("password")
	if problem := PasswordProblem(password); problem != "" {
		f.Fail("password", "%s", problem)
	} else if password != f.Raw("password_confirmation") {
		f.Fail("password", "The passwords do not match.")
	}
	return password
}

func (p *Pages) forgot(c *web.Ctx) error {
	if !p.mail.Enabled() {
		return web.NotFound
	}
	return c.Render("auth/ForgotPassword", web.Props{"status": c.Session.TakeStatus()})
}

func (p *Pages) sendReset(c *web.Ctx) error {
	if !p.mail.Enabled() {
		return web.NotFound
	}
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if !p.limiter.Allow("reset|"+c.ClientNetwork(), 10) {
		return errTooMany
	}
	email := readEmail(f)
	if err := f.Err(); err != nil {
		return err
	}
	if !p.limiter.Allow("reset|"+email, 2) {
		// Two links are already on their way to this address, whoever asked for them.
		c.Session.SetStatus(resetSent)
		return c.Back()
	}
	// The answer and the time it takes are the same whether or not the address has an account.
	base := c.BaseURL()
	ctx := c.Context()
	u, err := p.store.UserByEmail(ctx, email)
	if err == nil {
		token, err := p.store.AddPasswordReset(ctx, u.ID, time.Hour)
		if err != nil {
			return err
		}
		body := fmt.Sprintf("Someone asked to reset the password for your RYVR account.\n\nChoose a new password:\n%s/reset-password/%s\n\nThe link works for one hour. If this was not you, ignore this message.\n", base, token)
		p.notify(u.Email, "Reset your RYVR password", body)
	} else if !errors.Is(err, database.ErrNotFound) {
		return err
	}
	c.Session.SetStatus(resetSent)
	return c.Back()
}

const resetSent = "If that address has an account, a reset link is on its way."

func (p *Pages) reset(c *web.Ctx) error {
	u, err := p.store.PasswordReset(c.Context(), c.PathValue("token"))
	if errors.Is(err, database.ErrNotFound) {
		// No session: anyone can ask for this page as often as they like.
		return c.Redirect("/login?expired=1")
	}
	if err != nil {
		return err
	}
	return c.Render("auth/ResetPassword", web.Props{"email": u.Email, "token": c.PathValue("token"), "passwordRules": passwordRules})
}

func (p *Pages) saveReset(c *web.Ctx) error {
	if !p.limiter.Allow("saveReset|"+c.ClientNetwork(), 10) {
		return errTooMany
	}
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	password := readPassword(f)
	if err := f.Err(); err != nil {
		return err
	}
	u, err := p.store.PasswordReset(c.Context(), f.Text("token"))
	if errors.Is(err, database.ErrNotFound) {
		return web.Errors{"email": "That reset link has expired. Ask for a new one."}
	}
	if err != nil {
		return err
	}
	if err := p.store.SetPassword(c.Context(), u.ID, password, ""); err != nil {
		return err
	}
	if u, err = p.store.User(c.Context(), u.ID); err != nil {
		return err
	}
	p.rememberDevice(c, u)
	c.Session.SetStatus("Your password was changed. Sign in with the new one.")
	return c.Redirect("/login")
}

func (p *Pages) confirmPassword(c *web.Ctx, _ User) error {
	return c.Render("auth/ConfirmPassword", nil)
}

func (p *Pages) checkPassword(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	if err := p.verify(u, f.Raw("password"), "password"); err != nil {
		return err
	}
	confirm(c)
	return c.Redirect(c.Intended("/settings/security"))
}

// verify checks the user's own password again, with a limit on guesses.
func (p *Pages) verify(u User, password, field string) error {
	if !p.limiter.Allow(fmt.Sprintf("verify|%d", u.ID), 6) {
		return web.Errors{field: "Too many attempts. Try again in a minute."}
	}
	if !u.CheckPassword(password) {
		return web.Errors{field: "The password is not correct."}
	}
	return nil
}
