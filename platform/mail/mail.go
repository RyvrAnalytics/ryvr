// Package mail sends plain-text email over SMTP.
package mail

import (
	"crypto/tls"
	"errors"
	"fmt"
	"mime"
	"net"
	"net/mail"
	"net/smtp"
	"net/url"
	"strings"
	"time"

	"crypto/rand"
)

type Mailer struct {
	server *url.URL
	from   mail.Address
}

// New reads an address such as smtp://user:password@mail.example.com:587. Empty turns mail off.
func New(server, from string) (*Mailer, error) {
	if server == "" {
		return &Mailer{}, nil
	}
	u, err := url.Parse(server)
	if err != nil || u.Scheme != "smtp" && u.Scheme != "smtps" || u.Hostname() == "" {
		return nil, errors.New("RYVR_SMTP_URL must look like smtp://user:password@host:587")
	}
	a, err := mail.ParseAddress(from)
	if err != nil {
		return nil, errors.New("RYVR_MAIL_FROM must be an email address")
	}
	return &Mailer{u, *a}, nil
}

func (m *Mailer) Enabled() bool { return m.server != nil }

// Send delivers one message. Credentials are only sent over an encrypted connection.
func (m *Mailer) Send(to, subject, body string) error {
	if !m.Enabled() {
		return errors.New("mail is off")
	}
	recipient, err := mail.ParseAddress(to)
	if err != nil {
		return err
	}
	host, port := m.server.Hostname(), m.server.Port()
	if port == "" {
		port = map[string]string{"smtp": "587", "smtps": "465"}[m.server.Scheme]
	}
	conn, err := net.DialTimeout("tcp", net.JoinHostPort(host, port), 10*time.Second)
	if err != nil {
		return err
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(30 * time.Second)); err != nil {
		return err
	}
	if m.server.Scheme == "smtps" {
		conn = tls.Client(conn, &tls.Config{ServerName: host})
	}
	c, err := smtp.NewClient(conn, host)
	if err != nil {
		return err
	}
	if ok, _ := c.Extension("STARTTLS"); ok && m.server.Scheme == "smtp" {
		if err := c.StartTLS(&tls.Config{ServerName: host}); err != nil {
			return err
		}
	}
	if user := m.server.User; user != nil {
		password, _ := user.Password()
		// PlainAuth refuses to send a password without TLS.
		if err := c.Auth(smtp.PlainAuth("", user.Username(), password, host)); err != nil {
			return err
		}
	}
	if err := c.Mail(m.from.Address); err != nil {
		return err
	}
	if err := c.Rcpt(recipient.Address); err != nil {
		return err
	}
	w, err := c.Data()
	if err != nil {
		return err
	}
	if _, err := w.Write(m.message(*recipient, subject, body)); err != nil {
		return err
	}
	if err := w.Close(); err != nil {
		return err
	}
	return c.Quit()
}

func (m *Mailer) message(to mail.Address, subject, body string) []byte {
	_, domain, _ := strings.Cut(m.from.Address, "@")
	var b strings.Builder
	for _, h := range [][2]string{
		{"From", m.from.String()}, {"To", to.String()}, {"Subject", mime.QEncoding.Encode("utf-8", strings.Join(strings.Fields(subject), " "))},
		{"Date", time.Now().Format(time.RFC1123Z)}, {"Message-ID", "<" + rand.Text() + "@" + domain + ">"},
		{"MIME-Version", "1.0"}, {"Content-Type", "text/plain; charset=utf-8"}, {"Content-Transfer-Encoding", "8bit"},
	} {
		fmt.Fprintf(&b, "%s: %s\r\n", h[0], h[1])
	}
	b.WriteString("\r\n")
	b.WriteString(strings.ReplaceAll(strings.ReplaceAll(body, "\r\n", "\n"), "\n", "\r\n"))
	return []byte(b.String())
}
