package atoll_test

import (
	"context"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
	atoll "gitlab.com/digitalxero/atoll/clients/go"
)

func TestInvalidConfiguration(t *testing.T) {
	for _, url := range []string{"http://host", "https://u:p@host", "https://host/path", "https://host?a=1", "file:///dir"} {
		_, err := atoll.NewClient().WithToken(strings.Repeat("f", 64)).WithEndpoint(url).Build()
		require.ErrorContains(t, err, "HTTPS origin")
	}
	id := atoll.NewRequestID()
	assert.Regexp(t, "^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$", id)
	assert.NotEqual(t, id, atoll.NewRequestID())
}

func TestLivePeer(t *testing.T) {
	endpoint := os.Getenv("ATOLL_URL")
	if endpoint == "" {
		t.Skip("requires live peer")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	ca := []byte(os.Getenv("ATOLL_TEST_CA_PEM"))
	require.NotEmpty(t, ca)
	db, err := atoll.NewClient().WithEndpoint(endpoint).WithToken(os.Getenv("ATOLL_TOKEN")).WithCA(ca).Build()
	require.NoError(t, err)
	defer db.CloseIdleConnections()
	status, err := db.Status(ctx)
	require.NoError(t, err)
	assert.Equal(t, true, status["ready"])
	tables, err := db.Tables(ctx)
	require.NoError(t, err)
	assert.NotEmpty(t, tables["tables"])
	_, err = db.Checksums(ctx, "orders")
	var denied atoll.ServerError
	require.ErrorAs(t, err, &denied)
	assert.Equal(t, "42501", denied.Code())
	if token := os.Getenv("ATOLL_TEST_ADMIN"); token != "" {
		admin, err := atoll.NewClient().WithEndpoint(endpoint).WithToken(token).WithCA(ca).Build()
		require.NoError(t, err)
		defer admin.CloseIdleConnections()
		checks, err := admin.Checksums(ctx, "orders", 1)
		require.NoError(t, err)
		assert.Equal(t, "atoll-rows-v1", checks["algorithm"])
		groups := checks["groups"].([]any)
		require.Len(t, groups, 1)
		assert.Regexp(t, "^[a-f0-9]{64}$", groups[0].(map[string]any)["sha256"])
	}
	filter := map[string]any{"customer_id": "sdk-go"}
	stream, err := db.ChangesWhere(ctx, "orders", filter, "", true)
	require.NoError(t, err)
	defer stream.Close()
	var cursor string
	for cursor == "" {
		event, err := stream.Next()
		require.NoError(t, err)
		if event["kind"] == "ready" {
			cursor = event["cursor"].(string)
		}
	}
	row := map[string]any{"customer_id": "sdk-go", "id": "9007199254740993", "status": "東京"}
	rows := []map[string]any{row}
	tx, err := db.Transaction().Add("orders", "upsert", rows).Build()
	require.NoError(t, err)
	row["status"] = "after Build"
	saved, err := tx.Commit(ctx)
	require.NoError(t, err)
	again, err := tx.Commit(ctx)
	require.NoError(t, err)
	assert.Equal(t, saved, again)
	assert.Equal(t, uint64(1), saved.Affected())
	event, err := stream.Next()
	require.NoError(t, err)
	assert.Equal(t, saved.ID(), event["request_id"])
	require.NoError(t, stream.Close())
	replay, err := db.ChangesWhere(ctx, "orders", filter, cursor, false)
	require.NoError(t, err)
	defer replay.Close()
	repeated, err := replay.Next()
	require.NoError(t, err)
	assert.Equal(t, event, repeated)
	key := map[string]any{"customer_id": "sdk-go", "id": row["id"]}
	page, err := db.Scan(ctx, "orders", key, 10)
	require.NoError(t, err)
	assert.Equal(t, "東京", page["rows"].([]any)[0].(map[string]any)["status"])
	result, err := db.SQL(ctx, "SELECT id FROM orders WHERE customer_id=$1", "sdk-go")
	require.NoError(t, err)
	assert.Equal(t, []any{[]any{row["id"]}}, result["rows"])
	_, err = db.Write(ctx, "orders", "insert", rows, "")
	var fault atoll.ServerError
	require.ErrorAs(t, err, &fault)
	assert.Equal(t, "23505", fault.Code())
	assert.Equal(t, 409, fault.Status())
	outcomes, err := db.Pipeline(ctx, []map[string]any{
		{"table": "orders", "mode": "insert", "rows": rows, "request_id": atoll.NewRequestID()},
		{"table": "orders", "mode": "upsert", "rows": rows, "request_id": atoll.NewRequestID()},
	})
	require.NoError(t, err)
	assert.Equal(t, "23505", outcomes[0]["code"])
	assert.Contains(t, outcomes[1], "index")
	removed, err := db.Write(ctx, "orders", "delete", []map[string]any{key}, "")
	require.NoError(t, err)
	assert.Equal(t, uint64(1), removed.Affected())
}
