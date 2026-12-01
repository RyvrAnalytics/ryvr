// Package identity is the domain of people, what they may do, and the keys they issue.
package identity

import (
	"errors"
	"net/mail"
	"runtime"
	"slices"
	"strings"
	"time"

	"github.com/RyvrAnalytics/ryvr/platform/database"
	"golang.org/x/crypto/bcrypt"
)

var (
	// ErrTaken reports an email address that is already in use.
	ErrTaken = errors.New("already in use")
	// ErrLastOwner protects the install from losing its only owner.
	ErrLastOwner = errors.New("the only owner")
)

type Role string

const (
	Owner   Role = "owner"
	Admin   Role = "admin"
	Analyst Role = "analyst"
	Viewer  Role = "viewer"
)

var Roles = []Role{Owner, Admin, Analyst, Viewer}

func (r Role) Label() string { return strings.ToUpper(string(r[:1])) + string(r[1:]) }

type Capability string

const (
	ViewAnalytics    Capability = "analytics.view"
	ExportData       Capability = "analytics.export"
	UseAPI           Capability = "api.use"
	ManageGoals      Capability = "goals.manage"
	ManageSites      Capability = "projects.manage"
	ManageExclusions Capability = "exclusions.manage"
	ManageMembers    Capability = "members.manage"
	ManageAPIKeys    Capability = "api_keys.manage"
	ManageEmbeds     Capability = "embeds.manage"
	ManageInstall    Capability = "organization.manage"
	ManageOwners     Capability = "owners.manage"
)

var capabilities = func() map[Role][]Capability {
	viewer := []Capability{ViewAnalytics, ExportData}
	analyst := append(slices.Clone(viewer), ManageGoals, UseAPI)
	admin := append(slices.Clone(analyst), ManageSites, ManageExclusions, ManageMembers, ManageAPIKeys, ManageEmbeds)
	return map[Role][]Capability{Viewer: viewer, Analyst: analyst, Admin: admin, Owner: append(slices.Clone(admin), ManageInstall, ManageOwners)}
}()

// Can is the one place that says what a role may do.
func (r Role) Can(c Capability) bool { return slices.Contains(capabilities[r], c) }

// Abilities lists every capability for the interface.
func (r Role) Abilities() map[Capability]bool {
	out := map[Capability]bool{}
	for _, c := range capabilities[Owner] {
		out[c] = r.Can(c)
	}
	return out
}

type User struct {
	ID            int64
	Name, Email   string
	Role          Role
	TOTPSecret    string
	TOTPConfirmed bool
	RecoveryCodes []string
	// TOTPLockedUntil is set after many wrong codes.
	TOTPLockedUntil time.Time
	password        string
}

// Fingerprint changes when the password does, without revealing it.
func (u User) Fingerprint() string { return database.Digest("password:" + u.password)[:16] }

func (u User) Can(c Capability) bool { return u.Role.Can(c) }

// CheckPassword takes the same time for an unknown email: pass a zero User.
func (u User) CheckPassword(p string) bool {
	hash := u.password
	if hash == "" {
		hash = dummyHash
	}
	slow <- struct{}{}
	defer func() { <-slow }()
	return bcrypt.CompareHashAndPassword([]byte(hash), []byte(p)) == nil && u.password != ""
}

// slow bounds how many passwords are checked at once, so that sign-ins leave the processor to the rest.
var slow = make(chan struct{}, max(1, runtime.NumCPU()-1))

// PasswordCost is the work of one password check. Tests lower it.
var PasswordCost = 12

var dummyHash, _ = hashPassword("ryvr")

func hashPassword(p string) (string, error) {
	slow <- struct{}{}
	defer func() { <-slow }()
	h, err := bcrypt.GenerateFromPassword([]byte(p), PasswordCost)
	return string(h), err
}

// PasswordProblem explains why a password is not acceptable, or returns "".
func PasswordProblem(p string) string {
	switch {
	case len([]rune(p)) < 12:
		return "The password must be at least 12 characters."
	case len(p) > 72:
		return "The password must not be longer than 72 bytes."
	}
	return ""
}

// CleanEmail returns a plain address, or "" when it is not one.
func CleanEmail(v string) string {
	v = strings.TrimSpace(v)
	a, err := mail.ParseAddress(v)
	if err != nil || a.Address != v || len(v) > 255 {
		return ""
	}
	return strings.ToLower(v)
}

type Invitation struct {
	ID, Email, Inviter string
	Role               Role
	inviterID          int64
	ExpiresAt          time.Time
}

type Passkey struct {
	ID         string
	UserID     int64
	Name       string
	Credential string
	CreatedAt  time.Time
	LastUsedAt *time.Time
}

const (
	ScopeRead  = "analytics:read"
	ScopeEmbed = "embed:mint"

	personalPrefix = "ryvr_pat_"
	installPrefix  = "ryvr_org_"
)

var Scopes = []string{ScopeRead, ScopeEmbed}

// APIKey reads reports. A key without a user belongs to the install.
type APIKey struct {
	ID         string
	UserID     int64
	Owner      string
	Name       string
	LastFour   string
	Scopes     []string
	SiteIDs    []string // nil means every site
	CreatedAt  time.Time
	LastUsedAt *time.Time
	ExpiresAt  *time.Time
}

func (k APIKey) Has(scope string) bool { return slices.Contains(k.Scopes, scope) }

// Covers says whether the key may read a site.
func (k APIKey) Covers(siteID string) bool {
	return k.SiteIDs == nil || slices.Contains(k.SiteIDs, siteID)
}

func (k APIKey) Type() string {
	if k.UserID == 0 {
		return "org"
	}
	return "pat"
}

func (k APIKey) prefix() string {
	if k.UserID == 0 {
		return installPrefix
	}
	return personalPrefix
}

// Preview identifies a key without revealing it.
func (k APIKey) Preview() string { return k.prefix() + "…" + k.LastFour }
