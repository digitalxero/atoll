package atoll

import (
	"context"
	"encoding/json"
	"errors"
)

// TransactionBuilder collects writes to one placement. Build freezes the
// encoded request, so a retry of Commit sends the same UUID and rows.
type TransactionBuilder interface {
	Add(table, mode string, rows []map[string]any) TransactionBuilder
	WithRequestID(string) TransactionBuilder
	IfRevision(uint64) TransactionBuilder
	Build() (Transaction, error)
}

// Transaction is an immutable, retryable write.
type Transaction interface {
	Commit(context.Context) (Receipt, error)
}

type receipt struct {
	RequestID string `json:"id"`
	GroupID   uint64 `json:"group"`
	LogIndex  uint64 `json:"index"`
	Count     uint64 `json:"affected"`
}

func (r *receipt) ID() string       { return r.RequestID }
func (r *receipt) Group() uint64    { return r.GroupID }
func (r *receipt) Index() uint64    { return r.LogIndex }
func (r *receipt) Affected() uint64 { return r.Count }

type transaction struct {
	c       *client
	id      string
	expect  *uint64
	batches []map[string]any
	payload json.RawMessage
}

func (c *client) Transaction() TransactionBuilder { return &transaction{c: c} }
func (t *transaction) configure() *transaction {
	if t.payload == nil {
		return t
	}
	return &transaction{c: t.c}
}
func (t *transaction) Add(table, mode string, rows []map[string]any) TransactionBuilder {
	b := t.configure()
	b.batches = append(b.batches, map[string]any{"table": table, "mode": mode, "rows": rows})
	return b
}
func (t *transaction) WithRequestID(id string) TransactionBuilder {
	b := t.configure()
	b.id = id
	return b
}
func (t *transaction) IfRevision(v uint64) TransactionBuilder {
	b := t.configure()
	b.expect = &v
	return b
}
func (t *transaction) Build() (Transaction, error) {
	if t.payload != nil {
		return t, nil
	}
	if len(t.batches) == 0 {
		return nil, errors.New("a transaction needs at least one batch")
	}
	if t.id == "" {
		t.id = NewRequestID()
	}
	payload, err := json.Marshal(map[string]any{"request_id": t.id, "expect": t.expect, "batches": t.batches})
	if err != nil {
		return nil, err
	}
	t.payload = payload
	t.batches = nil
	return t, nil
}
func (t *transaction) Commit(ctx context.Context) (Receipt, error) {
	r, err := send[receipt](ctx, t.c, "transaction", t.payload)
	if err != nil {
		return nil, err
	}
	return &r, nil
}
func (c *client) Write(ctx context.Context, table, mode string, rows []map[string]any, requestID string) (Receipt, error) {
	tx, err := c.Transaction().WithRequestID(requestID).Add(table, mode, rows).Build()
	if err != nil {
		return nil, err
	}
	return tx.Commit(ctx)
}
