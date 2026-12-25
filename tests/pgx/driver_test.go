package pgx_test

import (
	"context"
	"os"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
)

func TestDriver(t *testing.T) {
	if os.Getenv("ATOLL_PGX_TEST") != "1" {
		t.Skip("run via tests/e2e.py --pgx on a disposable cluster")
	}

	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	db, err := pgx.Connect(ctx, "")
	require.NoError(t, err)
	defer func() { assert.NoError(t, db.Close(ctx)) }()
	require.NoError(t, db.Ping(ctx))

	_, err = db.Exec(ctx, "CREATE TABLE pgx_cases (id bigint primary key, label text, enabled boolean, data bytea)")
	require.NoError(t, err)
	source := pgx.CopyFromRows([][]any{
		{int64(9007199254740993), "東京", true, []byte{0, 10, 255}},
		{int64(9007199254740994), "Oregon", false, []byte{1, 2}},
	})
	n, err := db.CopyFrom(ctx, pgx.Identifier{"pgx_cases"}, []string{"id", "label", "enabled", "data"}, source)
	require.NoError(t, err)
	assert.Equal(t, int64(2), n)

	for _, mode := range []pgx.QueryExecMode{
		pgx.QueryExecModeCacheStatement, pgx.QueryExecModeCacheDescribe, pgx.QueryExecModeDescribeExec,
		pgx.QueryExecModeExec, pgx.QueryExecModeSimpleProtocol,
	} {
		var label string
		var enabled bool
		var data []byte
		err = db.QueryRow(ctx, "SELECT label, enabled, data FROM pgx_cases WHERE id=$1", mode, int64(9007199254740993)).Scan(&label, &enabled, &data)
		require.NoError(t, err, "%s", mode)
		assert.Equal(t, "東京", label)
		assert.True(t, enabled)
		assert.Equal(t, []byte{0, 10, 255}, data)
	}
	transaction, err := db.Begin(ctx)
	require.NoError(t, err)
	_, err = transaction.Exec(ctx, "INSERT INTO pgx_cases (id) VALUES ($1)", int64(9007199254740993))
	var duplicate *pgconn.PgError
	require.ErrorAs(t, err, &duplicate)
	assert.Equal(t, "23505", duplicate.Code)
	require.NoError(t, transaction.Rollback(ctx))

	var batch pgx.Batch
	batch.Queue("UPDATE pgx_cases SET label=$1 WHERE id=$2", "changed", int64(9007199254740994))
	batch.Queue("SELECT label FROM pgx_cases WHERE id=$1", int64(9007199254740994))
	result := db.SendBatch(ctx, &batch)
	tag, err := result.Exec()
	require.NoError(t, err)
	assert.Equal(t, int64(1), tag.RowsAffected())
	var label string
	require.NoError(t, result.QueryRow().Scan(&label))
	assert.Equal(t, "changed", label)
	require.NoError(t, result.Close())
	require.NoError(t, db.DeallocateAll(ctx))
	require.NoError(t, db.Ping(ctx))
}
