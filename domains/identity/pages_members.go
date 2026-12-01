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

const invitationTTL = 7 * 24 * time.Hour

// mayManage keeps admins from changing owners.
func mayManage(actor User, role Role) bool {
	return actor.Can(ManageMembers) && (role != Owner || actor.Can(ManageOwners))
}

func (p *Pages) members(c *web.Ctx, u User) error {
	users, err := p.store.Users(c.Context())
	if err != nil {
		return err
	}
	members := []web.Props{}
	for _, m := range users {
		members = append(members, web.Props{
			"id": m.ID, "name": m.Name, "email": m.Email, "role": m.Role, "role_label": m.Role.Label(),
			"two_factor": m.TOTPConfirmed, "is_you": m.ID == u.ID, "manageable": m.ID != u.ID && mayManage(u, m.Role),
		})
	}
	invitations := []web.Props{}
	if u.Can(ManageMembers) {
		pending, err := p.store.Invitations(c.Context())
		if err != nil {
			return err
		}
		for _, i := range pending {
			invitations = append(invitations, web.Props{"id": i.ID, "email": i.Email, "role": i.Role, "expires_at": i.ExpiresAt, "revocable": mayManage(u, i.Role)})
		}
	}
	roles := []web.Props{}
	for _, r := range Roles {
		if mayManage(u, r) {
			roles = append(roles, web.Props{"value": r, "label": r.Label()})
		}
	}
	return c.Render("workspace/Members", web.Props{"members": members, "invitations": invitations, "roles": roles, "canManage": u.Can(ManageMembers)})
}

func readRole(f *web.Form, actor User) Role {
	allowed := []string{}
	for _, r := range Roles {
		if mayManage(actor, r) {
			allowed = append(allowed, string(r))
		}
	}
	return Role(f.OneOf("role", allowed...))
}

func (p *Pages) invite(c *web.Ctx, u User) error {
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	email, role := readEmail(f), readRole(f, u)
	if err := f.Err(); err != nil {
		return err
	}
	if !p.limiter.Allow(fmt.Sprintf("invite|%d", u.ID), 20) {
		return web.Errors{"email": "Too many invitations. Try again in a minute."}
	}
	if _, err := p.store.UserByEmail(c.Context(), email); err == nil {
		return web.Errors{"email": "This person is already a member."}
	} else if !errors.Is(err, database.ErrNotFound) {
		return err
	}
	token, err := p.store.Invite(c.Context(), email, role, u, invitationTTL)
	if errors.Is(err, ErrChanged) {
		return web.Forbidden
	}
	if err != nil {
		return err
	}
	link := c.BaseURL() + "/invitations/" + token
	c.Session.Once("invitationLink", link)
	if !p.mail.Enabled() {
		c.Session.Toast("Invitation created. Send the link to them.")
		return c.Back()
	}
	body := fmt.Sprintf("%s invited you to %s on RYVR.\n\nAccept the invitation:\n%s\n\nThe link works for seven days.\n", u.Name, p.install(c), link)
	if err := p.mail.Send(email, "You are invited to "+p.install(c), body); err != nil {
		slog.Error("invitation email not sent", "error", err)
		c.Session.ToastError("The email could not be sent. Send the link yourself.")
	} else {
		c.Session.Toast("Invitation sent.")
	}
	return c.Back()
}

func (p *Pages) member(c *web.Ctx) (User, error) {
	id, err := strconv.ParseInt(c.PathValue("id"), 10, 64)
	if err != nil {
		return User{}, web.NotFound
	}
	m, err := p.store.User(c.Context(), id)
	if errors.Is(err, database.ErrNotFound) {
		err = web.NotFound
	}
	return m, err
}

func (p *Pages) setRole(c *web.Ctx, u User) error {
	m, err := p.member(c)
	if err != nil {
		return err
	}
	f, err := c.ReadForm()
	if err != nil {
		return err
	}
	role := readRole(f, u)
	if err := f.Err(); err != nil {
		return err
	}
	if !mayManage(u, m.Role) {
		return web.Forbidden
	}
	if err := p.store.SetRoleBy(c.Context(), u, m, role); errors.Is(err, ErrChanged) {
		return web.Forbidden
	} else if errors.Is(err, ErrLastOwner) {
		return web.Errors{"role": "There must be at least one owner."}
	} else if err != nil {
		return err
	}
	c.Session.Toast("Role updated.")
	return c.Back()
}

func (p *Pages) removeMember(c *web.Ctx, u User) error {
	m, err := p.member(c)
	if err != nil {
		return err
	}
	// Leaving is deleting your own account, which asks for the password.
	if m.ID == u.ID || !mayManage(u, m.Role) {
		return web.Forbidden
	}
	if err := p.store.DeleteUserBy(c.Context(), u, m); errors.Is(err, ErrChanged) {
		return web.Forbidden
	} else if errors.Is(err, ErrLastOwner) {
		c.Session.ToastError("There must be at least one owner.")
		return c.Back()
	} else if err != nil {
		return err
	}
	c.Session.Toast(m.Name + " was removed.")
	return c.Back()
}

func (p *Pages) revokeInvitation(c *web.Ctx, u User) error {
	pending, err := p.store.Invitations(c.Context())
	if err != nil {
		return err
	}
	for _, i := range pending {
		if i.ID != c.PathValue("id") {
			continue
		}
		if !mayManage(u, i.Role) {
			return web.Forbidden
		}
		if err := p.store.DeleteInvitation(c.Context(), i.ID); err != nil {
			return err
		}
		c.Session.Toast("Invitation revoked.")
		return c.Back()
	}
	return web.NotFound
}

func (p *Pages) showInvitation(c *web.Ctx) error {
	token := c.PathValue("token")
	i, err := p.store.Invitation(c.Context(), token)
	if errors.Is(err, database.ErrNotFound) {
		return web.Status{Code: 404, Message: "This invitation has expired or was already used."}
	}
	if err != nil {
		return err
	}
	u, err := p.gate.Current(c)
	if err != nil {
		return err
	}
	var signedIn any
	if u != nil {
		signedIn = u.Email
	} else {
		c.Session.SetValue("invitation", token)
	}
	return c.Render("invitations/Show", web.Props{
		"workspace": p.install(c), "email": i.Email, "role": strings.ToLower(i.Role.Label()), "inviter": i.Inviter, "signedInAs": signedIn,
	})
}
