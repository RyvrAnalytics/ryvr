package web

import (
	"encoding/json"
	"fmt"
	"io"
	"mime"
	"net/http"
	"strconv"
	"strings"
)

const maxForm = 1 << 20

// Form is submitted input with the errors found in it.
type Form struct {
	values map[string]any
	Errors Errors
}

// ReadForm accepts JSON and ordinary forms.
func (c *Ctx) ReadForm() (*Form, error) {
	f := &Form{values: map[string]any{}, Errors: Errors{}}
	c.Body = http.MaxBytesReader(c.W, c.Body, maxForm)
	kind, _, _ := mime.ParseMediaType(c.Request.Header.Get("Content-Type"))
	if kind == "application/json" {
		raw, err := io.ReadAll(c.Body)
		if err != nil {
			return nil, Status{http.StatusBadRequest, "The request is too large."}
		}
		if len(raw) > 0 && json.Unmarshal(raw, &f.values) != nil {
			return nil, Status{http.StatusBadRequest, "The request could not be read."}
		}
		if f.values == nil {
			f.values = map[string]any{}
		}
		return f, nil
	}
	if err := c.ParseMultipartForm(maxForm); err != nil && err != http.ErrNotMultipart {
		return nil, Status{http.StatusBadRequest, "The request could not be read."}
	}
	for k, v := range c.PostForm {
		if name, ok := strings.CutSuffix(k, "[]"); ok {
			list := []any{}
			for _, x := range v {
				list = append(list, x)
			}
			f.values[name] = list
		} else if len(v) > 0 {
			f.values[k] = v[0]
		}
	}
	return f, nil
}

// Text returns a trimmed value.
func (f *Form) Text(key string) string { return strings.TrimSpace(f.Raw(key)) }

// Raw returns a value as it was typed, for passwords.
func (f *Form) Raw(key string) string {
	switch v := f.values[key].(type) {
	case string:
		return v
	case float64:
		return strconv.FormatFloat(v, 'f', -1, 64)
	case bool:
		return strconv.FormatBool(v)
	}
	return ""
}

func (f *Form) Bool(key string) bool {
	switch v := f.values[key].(type) {
	case bool:
		return v
	case float64:
		return v != 0
	case string:
		return v == "1" || v == "true" || v == "on"
	}
	return false
}

func (f *Form) Int(key string) int {
	n, _ := strconv.Atoi(f.Text(key))
	return n
}

// List returns the text items of a list, or nil when the key is missing or null.
func (f *Form) List(key string) []string {
	v, ok := f.values[key].([]any)
	if !ok {
		return nil
	}
	out := []string{}
	for _, x := range v {
		if s, ok := x.(string); ok {
			out = append(out, strings.TrimSpace(s))
		}
	}
	return out
}

// Required returns a text of at most limit characters, or records an error.
func (f *Form) Required(key string, limit int) string {
	v := f.Text(key)
	if v == "" {
		f.Fail(key, "The %s field is required.", strings.ReplaceAll(key, "_", " "))
	}
	return f.max(key, v, limit)
}

// Optional returns a text of at most limit characters.
func (f *Form) Optional(key string, limit int) string { return f.max(key, f.Text(key), limit) }

func (f *Form) max(key, v string, limit int) string {
	if len([]rune(v)) > limit {
		f.Fail(key, "The %s must not be longer than %d characters.", strings.ReplaceAll(key, "_", " "), limit)
	}
	return v
}

// OneOf returns a value from the list, or records an error.
func (f *Form) OneOf(key string, allowed ...string) string {
	v := f.Text(key)
	for _, a := range allowed {
		if v == a {
			return v
		}
	}
	f.Fail(key, "The selected %s is not valid.", strings.ReplaceAll(key, "_", " "))
	return ""
}

// Fail records the first error for a field.
func (f *Form) Fail(key, format string, args ...any) {
	if _, ok := f.Errors[key]; !ok {
		f.Errors[key] = fmt.Sprintf(format, args...)
	}
}

// Err is nil when the form is valid.
func (f *Form) Err() error {
	if len(f.Errors) == 0 {
		return nil
	}
	return f.Errors
}
