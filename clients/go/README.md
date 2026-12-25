# Atoll for Go

Import `gitlab.com/digitalxero/atoll/clients/go` as `atoll`. One client holds
a connection pool for a single HTTPS origin and uses only the supplied CA.
The example expects a context named `ctx` and the CA file's contents in `pem`.

```go
db, err := atoll.NewClient().WithEndpoint(os.Getenv("ATOLL_URL")).
    WithToken(os.Getenv("ATOLL_TOKEN")).WithCA(pem).Build()
if err != nil { return err }
defer db.CloseIdleConnections()

tx, err := db.Transaction().Add("orders", "upsert", []map[string]any{
    {"customer_id": "demo", "id": "42", "status": "sent"},
}).Build()
if err != nil { return err }
if _, err = tx.Commit(ctx); err != nil { return err }
stream, err := db.Changes(ctx, "orders", "", true)
if err != nil { return err }
defer stream.Close()
for {
    event, err := stream.Next()
    if err != nil { return err }
    if event["kind"] == "reset" { break }
    fmt.Println(event["kind"])
}
```

A built transaction is immutable. Reuse it for identical retries within the
receipt window. Generic JSON numbers are decoded as `json.Number`. Bigint
and exact decimal values arrive as strings. Use a cancellable context for
streams. Persist the last applied cursor and resume with
`db.Changes(ctx, "orders", cursor, false)`. On reset or SQLSTATE 72000
discard the cached table and request a fresh snapshot.
