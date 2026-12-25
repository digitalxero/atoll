// Package atoll connects to one Atoll peer over authenticated HTTPS.
// Clients are safe for concurrent use. Configure builders before sharing.
package atoll

import (
	"bufio"
	"bytes"
	"context"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"
)

const maxBody = 64 << 20

var identifier = regexp.MustCompile("^[a-z_][a-z_0-9]{0,62}$")

// ClientBuilder configures an endpoint with its own trust root. Use NewClient.
type ClientBuilder interface {
	WithEndpoint(string) ClientBuilder
	WithToken(string) ClientBuilder
	WithCA([]byte) ClientBuilder
	WithTimeout(time.Duration) ClientBuilder
	Build() (Client, error)
}

// Client exposes the native protocol. Pass a cancellable context to Changes.
type Client interface {
	Status(context.Context) (map[string]any, error)
	Tables(context.Context) (map[string]any, error)
	SQL(ctx context.Context, statement string, params ...any) (map[string]any, error)
	Scan(ctx context.Context, table string, filter map[string]any, limit int) (map[string]any, error)
	Write(ctx context.Context, table, mode string, rows []map[string]any, requestID string) (Receipt, error)
	Transaction() TransactionBuilder
	Pipeline(ctx context.Context, writes []map[string]any) ([]map[string]any, error)
	Backup(ctx context.Context, groups ...uint64) (map[string]any, error)
	Checksums(ctx context.Context, table string, groups ...uint64) (map[string]any, error)
	Changes(ctx context.Context, table, cursor string, snapshot bool) (Stream, error)
	ChangesWhere(ctx context.Context, table string, filter map[string]any, cursor string, snapshot bool) (Stream, error)
	Checkpoint(context.Context) (map[string]any, error)
	Transfer(ctx context.Context, group, target uint64) (map[string]any, error)
	CloseIdleConnections()
}

// Receipt identifies a committed transaction in its replication group.
type Receipt interface {
	ID() string
	Group() uint64
	Index() uint64
	Affected() uint64
}

// ServerError carries the server's SQLSTATE, including 72000 for expired cursors.
type ServerError interface {
	error
	Code() string
	Status() int
}

type serverError struct {
	code    string
	status  int
	message string
}

func (e *serverError) Error() string { return e.code + " " + e.message }
func (e *serverError) Code() string  { return e.code }
func (e *serverError) Status() int   { return e.status }

type client struct {
	endpoint string
	token    string
	ca       []byte
	timeout  time.Duration
	http     *http.Client
}

// NewClient starts a builder with a 125 second request deadline.
func NewClient() ClientBuilder { return &client{timeout: 125 * time.Second} }
func (c *client) configure() *client {
	if c.http == nil {
		return c
	}
	return &client{endpoint: c.endpoint, token: c.token, ca: c.ca, timeout: c.timeout}
}
func (c *client) WithEndpoint(v string) ClientBuilder { b := c.configure(); b.endpoint = v; return b }
func (c *client) WithToken(v string) ClientBuilder    { b := c.configure(); b.token = v; return b }
func (c *client) WithCA(v []byte) ClientBuilder       { b := c.configure(); b.ca = bytes.Clone(v); return b }
func (c *client) WithTimeout(v time.Duration) ClientBuilder {
	b := c.configure()
	b.timeout = v
	return b
}
func (c *client) Build() (Client, error) {
	if c.http != nil {
		return c, nil
	}
	u, err := url.Parse(c.endpoint)
	if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil || u.RawQuery != "" || u.ForceQuery || u.Fragment != "" || u.RawPath != "" || (u.Path != "" && u.Path != "/") {
		return nil, errors.New("expected an HTTPS origin")
	}
	if _, err = hex.DecodeString(c.token); len(c.token) != 64 || err != nil {
		return nil, errors.New("invalid token")
	}
	if c.timeout <= 0 {
		return nil, errors.New("positive timeout required")
	}
	roots := x509.NewCertPool()
	if !roots.AppendCertsFromPEM(c.ca) {
		return nil, errors.New("invalid cluster CA")
	}
	c.endpoint = "https://" + u.Host
	c.http = &http.Client{
		Transport: &http.Transport{
			DialContext:         (&net.Dialer{Timeout: 5 * time.Second, KeepAlive: 30 * time.Second}).DialContext,
			TLSClientConfig:     &tls.Config{RootCAs: roots, MinVersion: tls.VersionTLS12},
			TLSHandshakeTimeout: 5 * time.Second, ResponseHeaderTimeout: c.timeout,
			IdleConnTimeout: 60 * time.Second, ForceAttemptHTTP2: true, MaxIdleConnsPerHost: 32,
		},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	return c, nil
}
func (c *client) CloseIdleConnections() { c.http.CloseIdleConnections() }

func (c *client) request(ctx context.Context, path string, data any) (*http.Response, error) {
	var body io.Reader
	method := http.MethodGet
	if data != nil {
		payload, err := json.Marshal(data)
		if err != nil {
			return nil, err
		}
		body = bytes.NewReader(payload)
		method = http.MethodPost
	}
	req, err := http.NewRequestWithContext(ctx, method, c.endpoint+"/v1/"+path, body)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Authorization", "Bearer "+c.token)
	req.Header.Set("User-Agent", "atoll-go/0.1.0-preview.1")
	if data != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := c.http.Do(req)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode/100 != 2 {
		defer resp.Body.Close()
		var fault struct{ Code, Message string }
		if err = json.NewDecoder(io.LimitReader(resp.Body, 65536)).Decode(&fault); err != nil || fault.Code == "" {
			return nil, fmt.Errorf("Atoll returned HTTP %d", resp.StatusCode)
		}
		return nil, &serverError{fault.Code, resp.StatusCode, fault.Message}
	}
	return resp, nil
}

func send[T any](ctx context.Context, c *client, path string, data any) (T, error) {
	var result T
	ctx, cancel := context.WithTimeout(ctx, c.timeout)
	defer cancel()
	resp, err := c.request(ctx, path, data)
	if err != nil {
		return result, err
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxBody+1))
	if err != nil {
		return result, err
	}
	if len(body) > maxBody {
		return result, errors.New("result exceeds 64 MiB")
	}
	err = decode(body, &result)
	return result, err
}

func decode(data []byte, result any) error {
	if !json.Valid(data) {
		return errors.New("invalid Atoll JSON")
	}
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.UseNumber()
	return dec.Decode(result)
}

func (c *client) Status(ctx context.Context) (map[string]any, error) {
	return send[map[string]any](ctx, c, "status", nil)
}
func (c *client) Tables(ctx context.Context) (map[string]any, error) {
	return send[map[string]any](ctx, c, "tables", nil)
}
func (c *client) SQL(ctx context.Context, statement string, params ...any) (map[string]any, error) {
	if params == nil {
		params = []any{}
	}
	return send[map[string]any](ctx, c, "sql", map[string]any{"sql": statement, "params": params})
}
func (c *client) Scan(ctx context.Context, table string, filter map[string]any, limit int) (map[string]any, error) {
	if filter == nil {
		filter = map[string]any{}
	}
	return send[map[string]any](ctx, c, "scan", map[string]any{"table": table, "filter": filter, "limit": limit})
}
func (c *client) Backup(ctx context.Context, groups ...uint64) (map[string]any, error) {
	if groups == nil {
		groups = []uint64{}
	}
	return send[map[string]any](ctx, c, "admin/backup", map[string]any{"groups": groups})
}
func (c *client) Checksums(ctx context.Context, table string, groups ...uint64) (map[string]any, error) {
	if groups == nil {
		groups = []uint64{}
	}
	return send[map[string]any](ctx, c, "admin/checksums", map[string]any{"table": table, "groups": groups})
}
func (c *client) Pipeline(ctx context.Context, writes []map[string]any) ([]map[string]any, error) {
	ids := make([]string, len(writes))
	for i, write := range writes {
		id, ok := write["request_id"].(string)
		if !ok || id == "" {
			return nil, errors.New("supply request_id for each write")
		}
		ids[i] = strings.ToLower(id)
	}
	result, err := send[struct{ Results []map[string]any }](ctx, c, "pipeline", map[string]any{"writes": writes})
	if err != nil {
		return nil, err
	}
	if len(result.Results) != len(ids) {
		return nil, errors.New("incomplete pipeline response")
	}
	for i, r := range result.Results {
		if r["id"] != ids[i] {
			return nil, errors.New("mismatched pipeline response")
		}
	}
	return result.Results, nil
}
func (c *client) Checkpoint(ctx context.Context) (map[string]any, error) {
	return send[map[string]any](ctx, c, "admin/checkpoint", map[string]any{})
}
func (c *client) Transfer(ctx context.Context, group, target uint64) (map[string]any, error) {
	return send[map[string]any](ctx, c, "admin/transfer", map[string]uint64{"group": group, "to": target})
}

// Stream delivers events in server order. Always close it when leaving a loop.
type Stream interface {
	Next() (map[string]any, error)
	io.Closer
}
type feed struct {
	io.Closer
	scanner *bufio.Scanner
	reset   bool
}

func (c *client) Changes(ctx context.Context, table, cursor string, snapshot bool) (Stream, error) {
	return c.ChangesWhere(ctx, table, nil, cursor, snapshot)
}
func (c *client) ChangesWhere(ctx context.Context, table string, filter map[string]any, cursor string, snapshot bool) (Stream, error) {
	if !identifier.MatchString(table) {
		return nil, errors.New("invalid table")
	}
	if cursor != "" && snapshot {
		return nil, errors.New("snapshot and cursor are mutually exclusive")
	}
	path := "changes/" + table
	var body any
	if len(filter) > 0 {
		payload := map[string]any{"filter": filter, "snapshot": snapshot}
		if cursor != "" {
			payload["cursor"] = cursor
		}
		body = payload
	} else {
		values := url.Values{}
		if cursor != "" {
			values.Set("cursor", cursor)
		}
		if snapshot {
			values.Set("snapshot", "true")
		}
		path += "?" + values.Encode()
	}
	resp, err := c.request(ctx, path, body)
	if err != nil {
		return nil, err
	}
	if strings.Split(resp.Header.Get("Content-Type"), ";")[0] != "text/event-stream" {
		return nil, errors.Join(errors.New("expected a change stream"), resp.Body.Close())
	}
	scanner := bufio.NewScanner(resp.Body)
	scanner.Buffer(make([]byte, 8192), maxBody)
	return &feed{Closer: resp.Body, scanner: scanner}, nil
}
func (s *feed) Next() (map[string]any, error) {
	if s.reset {
		return nil, io.EOF
	}
	for s.scanner.Scan() {
		data, ok := bytes.CutPrefix(s.scanner.Bytes(), []byte("data:"))
		if !ok {
			continue
		}
		var event map[string]any
		if err := decode(data, &event); err != nil {
			return nil, err
		}
		s.reset = event["kind"] == "reset"
		return event, nil
	}
	if err := s.scanner.Err(); err != nil {
		return nil, err
	}
	return nil, io.ErrUnexpectedEOF
}

// NewRequestID returns a new UUIDv4 suitable for retrying one logical write.
func NewRequestID() string {
	var b [16]byte
	rand.Read(b[:])
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[:4], b[4:6], b[6:8], b[8:10], b[10:])
}
