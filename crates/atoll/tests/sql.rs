#![forbid(unsafe_code)]
use atoll::{
    config::{Node, Role, Tls, Topology, provision},
    engine::{Database, Jobs},
    error::Result,
    schema::{Cell, Kind},
    sql::{QueryResult, Session},
};
use std::{net::TcpListener, sync::Arc, time::Duration};
use tokio::sync::watch;
async fn execute(s: &mut Session, sql: &str, args: &[Cell]) -> Result<QueryResult> {
    let statements = Session::parse(sql)?;
    let mut last = None;
    for stmt in statements {
        let p = s.prepare(stmt, vec![]).await?;
        last = Some(s.execute(&p, args).await?);
    }
    Ok(last.unwrap())
}
fn data(values: &[&str]) -> Vec<Cell> {
    values.iter().map(|v| Some(v.to_string())).collect()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn typed_plans_optimistic_transactions_and_relational_operators() {
    let dir = tempfile::tempdir().unwrap();
    let mut top = Topology::local(1, 7432).unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    top.peers[0].raft = socket.local_addr().unwrap().port();
    provision(dir.path(), top, "127.0.0.1".parse().unwrap()).unwrap();
    let node = Arc::new(Node::load(&dir.path().join("node-1")).unwrap());
    let tls = Tls::load(&node).unwrap();
    drop(socket);
    let mut jobs = Jobs::new();
    let (stop, rx) = watch::channel(false);
    let db = Database::start(node, &tls, &mut jobs, rx).await.unwrap();
    for _ in 0..40 {
        if db.ready().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut s = Session::new(db.clone(), Role::Writer, 1, "atoll");
    let mut s2 = Session::new(db.clone(), Role::Writer, 2, "atoll");
    let mut reader = Session::new(db.clone(), Role::Reader, 3, "atoll");
    let metadata = execute(
        &mut reader,
        "SELECT concat_ws('/', 'a', NULL, 'b'), pg_size_pretty(10240),
                pg_size_pretty(-3145728), current_setting('TimeZone'),
                current_setting('missing', true),
                array_to_string(ARRAY['a'] || ARRAY(SELECT 'x.' || v
                                 FROM pg_catalog.unnest(ARRAY['b','c']) v ORDER BY 1), ',')",
        &[],
    )
    .await
    .unwrap();
    let mut expected = data(&["a/b", "10 kB", "-3072 kB", "UTC"]);
    expected.extend([None, Some("a,x.b,x.c".into())]);
    assert_eq!(metadata.rows, [expected]);
    // psql 17+ asks for ACL array lengths. Empty arrays and missing
    // dimensions return NULL, unlike cardinality of an empty array.
    let lengths = execute(
        &mut reader,
        "SELECT pg_catalog.array_length(ARRAY['a', NULL, 'b'], 1),
                array_length('{2,3}'::smallint[], 1), cardinality('{}'::text[]),
                array_length('{}'::text[], 1), array_length(ARRAY['a'], 2),
                array_length(NULL::text[], 1)",
        &[],
    )
    .await
    .unwrap();
    let mut expected = data(&["3", "2", "0"]);
    expected.extend([None, None, None]);
    assert_eq!(lengths.rows, [expected]);
    // Unpartitioned tables have no ancestors. psql 18+ unions that
    // empty set with the relation itself to discover constraints.
    assert!(
        execute(&mut reader, "SELECT pg_partition_ancestors('orders')", &[])
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    let matches = execute(
        &mut reader,
        "
        SELECT 'orders'::regclass IN (
                  SELECT pg_catalog.pg_partition_ancestors('orders')
                  UNION ALL VALUES ('orders'::pg_catalog.regclass)),
               3 NOT IN (SELECT generate_series(1,2) UNION VALUES (3)),
               3 IN (SELECT 1 UNION ALL VALUES (NULL)),
               3 NOT IN (SELECT 1 UNION ALL VALUES (NULL)),
               1 IN (SELECT 1 UNION ALL VALUES (NULL)),
               NULL::integer IN (SELECT generate_series(2,1)),
               NOT EXISTS (SELECT pg_partition_ancestors('orders'))",
        &[],
    )
    .await
    .unwrap();
    let mut expected = data(&["true", "false"]);
    expected.extend([None, None]);
    expected.extend(data(&["true", "false", "true"]));
    assert_eq!(matches.rows, [expected]);
    let expanded = execute(
        &mut reader,
        "
        SELECT n, unnest(v) AS item FROM (
            VALUES (1, '{2,NULL,3}'::smallint[]), (2, '{9}'::smallint[])
        ) AS t(n,v) WHERE n = 1",
        &[],
    )
    .await
    .unwrap();
    assert_eq!(
        expanded.rows,
        [
            data(&["1", "2"]),
            vec![Some("1".into()), None],
            data(&["1", "3"])
        ]
    );
    assert!(
        execute(&mut reader, "SELECT generate_series(1,65537)", &[])
            .await
            .is_err()
    );
    assert!(
        execute(
            &mut reader,
            "SELECT pg_partition_ancestors('missing_relation')",
            &[]
        )
        .await
        .is_err()
    );
    // psql 15 includes memberships via a correlated JOIN. Newer clients
    // query the same catalog separately from the role listing.
    let roles = execute(
        &mut reader,
        "SELECT r.rolname,
             ARRAY(SELECT b.rolname FROM pg_catalog.pg_auth_members m
                   JOIN pg_catalog.pg_roles b ON m.roleid = b.oid WHERE m.member = r.oid),
             pg_catalog.shobj_description(r.oid, 'pg_authid')
         FROM pg_catalog.pg_roles r ORDER BY 1",
        &[],
    )
    .await
    .unwrap();
    assert_eq!(
        roles.rows,
        ["atoll", "reader"].map(|name| vec![Some(name.into()), Some("[]".into()), None])
    );
    let joined = execute(
        &mut reader,
        "SELECT r.rolname,
            (SELECT b.rolname FROM pg_roles a JOIN pg_roles b ON b.oid = a.oid WHERE a.oid = r.oid),
            (SELECT count(*) FROM pg_roles a LEFT JOIN pg_auth_members m ON m.roleid = a.oid
             WHERE a.oid = r.oid AND m.member IS NULL)
         FROM pg_roles r ORDER BY 1",
        &[],
    )
    .await
    .unwrap();
    assert_eq!(
        joined.rows,
        [
            data(&["atoll", "atoll", "1"]),
            data(&["reader", "reader", "1"])
        ]
    );
    let ranked = execute(
        &mut s,
        "SELECT team,score,pos,ranking,compact FROM (
        SELECT team,score,row_number() OVER (PARTITION BY team ORDER BY score DESC,seq) AS pos,
          rank() OVER (PARTITION BY team ORDER BY score DESC) AS ranking,
          dense_rank() OVER (PARTITION BY team ORDER BY score DESC) AS compact
        FROM (VALUES ('a',2,5),('a',1,5),('b',3,7),('a',5,4),('a',6,9)) AS raw(team,seq,score)
        WHERE score < $1
    ) ranked ORDER BY team, pos",
        &data(&["9"]),
    )
    .await
    .unwrap();
    assert_eq!(
        ranked.rows,
        [
            data(&["a", "5", "1", "1", "1"]),
            data(&["a", "5", "2", "1", "1"]),
            data(&["a", "4", "3", "3", "2"]),
            data(&["b", "7", "1", "1", "1"])
        ]
    );
    let ddl = "CREATE TABLE carts (id bigint PRIMARY KEY, region text NOT NULL, amount numeric DEFAULT 0, active bool DEFAULT true, meta jsonb)";
    execute(&mut s, "BEGIN", &[]).await.unwrap();
    execute(&mut s, ddl, &[]).await.unwrap();
    let sql = "INSERT INTO carts(id,region,amount,meta) VALUES ($1,$2,$3,$4) RETURNING id, amount, active";
    let plan = s
        .prepare(Session::parse(sql).unwrap().remove(0), vec![])
        .await
        .unwrap();
    assert_eq!(
        plan.params,
        vec![Kind::Bigint, Kind::Text, Kind::Numeric, Kind::Jsonb]
    );
    let out = s
        .execute(&plan, &data(&["1", "East", "10.25", "{\"code\":42}"]))
        .await
        .unwrap();
    assert_eq!(out.rows, [data(&["1", "10.25", "true"])]);
    assert_eq!(
        execute(&mut s2, "SELECT * FROM carts", &[])
            .await
            .unwrap_err()
            .code,
        "42P01"
    );
    execute(&mut s, "SAVEPOINT before_duplicate", &[])
        .await
        .unwrap();
    assert_eq!(
        execute(&mut s, "INSERT INTO carts(id,region) VALUES(1,'West')", &[])
            .await
            .unwrap_err()
            .code,
        "23505"
    );
    assert!(s.failed());
    assert_eq!(
        execute(&mut s, "SELECT 1", &[]).await.unwrap_err().code,
        "25P02"
    );
    execute(&mut s, "ROLLBACK TO SAVEPOINT before_duplicate", &[])
        .await
        .unwrap();
    assert!(!s.failed());
    execute(
        &mut s,
        "INSERT INTO carts (id,region,amount) VALUES (2,'West',20.5),(3,'West',30.5); COMMIT",
        &[],
    )
    .await
    .unwrap();
    let result=execute(&mut reader,"SELECT region, count(*) n, sum(amount) AS total FROM carts WHERE active AND amount BETWEEN 1 AND 31 GROUP BY region HAVING count(*) > 0 ORDER BY total DESC",&[]).await.unwrap();
    assert_eq!(
        result.rows,
        [data(&["West", "2", "51"]), data(&["East", "1", "10.25"])]
    );
    let result=execute(&mut s,"SELECT a.id, upper(b.region), a.meta->>'code' FROM carts a JOIN carts b ON a.id = b.id WHERE a.region ILIKE 'ea%' AND a.id IN (1,2) ORDER BY 1 LIMIT 1",&[]).await.unwrap();
    assert_eq!(result.rows, [data(&["1", "EAST", "42"])]);
    assert_eq!(
        execute(&mut reader, "DELETE FROM carts", &[])
            .await
            .unwrap_err()
            .code,
        "25006"
    );
    assert!(
        execute(&mut s, "UPDATE carts SET id=5 WHERE id=1", &[])
            .await
            .is_err()
    );
    execute(
        &mut s,
        "BEGIN; UPDATE carts SET amount=amount + 1 WHERE id=1",
        &[],
    )
    .await
    .unwrap();
    assert_eq!(
        execute(&mut s, "SELECT amount FROM carts WHERE id=1", &[])
            .await
            .unwrap()
            .rows,
        [data(&["11.25"])]
    );
    execute(&mut s2,"INSERT INTO carts(id,region,amount) VALUES (1,'East',9.25) ON CONFLICT (id) DO UPDATE SET amount=excluded.amount",&[]).await.unwrap();
    assert_eq!(
        execute(&mut s, "COMMIT", &[]).await.unwrap_err().code,
        "40001"
    );
    assert_eq!(
        execute(&mut s, "SELECT amount FROM carts WHERE id=1", &[])
            .await
            .unwrap()
            .rows,
        [data(&["9.25"])]
    );
    execute(&mut s, "BEGIN; DROP TABLE carts; ROLLBACK", &[])
        .await
        .unwrap();
    let out=execute(&mut s,"SELECT column_name FROM information_schema.columns WHERE table_name='carts' ORDER BY ordinal_position LIMIT 1 OFFSET 2",&[]).await.unwrap();
    assert_eq!(out.rows, [data(&["amount"])]);
    let out=execute(&mut s,"SELECT NULL AND true, NULL OR true, NULL IS NOT DISTINCT FROM NULL, coalesce(NULL,12), 7/2, 2+3*4",&[]).await.unwrap();
    assert_eq!(
        out.rows[0],
        [
            None,
            Some("true".into()),
            Some("true".into()),
            Some("12".into()),
            Some("3".into()),
            Some("14".into())
        ]
    );
    assert_eq!(
        execute(&mut s, "SELECT 1/0", &[]).await.unwrap_err().code,
        "22012"
    );
    let out = execute(
        &mut s,
        "DELETE FROM carts WHERE id=1 RETURNING id,amount",
        &[],
    )
    .await
    .unwrap();
    assert_eq!(out.rows, [data(&["1", "9.25"])]);
    execute(&mut s, "DROP TABLE carts", &[]).await.unwrap();
    assert!(db.schema("carts").await.is_err());
    stop.send_replace(true);
    while let Some(job) = jobs.join_next().await {
        job.unwrap().unwrap();
    }
}

#[test]
fn copy_accepts_one_terminator_without_swallowing_inline_data() {
    for sql in [
        "COPY example (id) FROM STDIN BINARY;",
        "COPY example (id) FROM STDIN BINARY; -- end\n",
        "COPY example (id) FROM STDIN WITH (FORMAT BINARY)",
    ] {
        let statements = Session::parse(sql).unwrap();
        assert!(
            matches!(&statements[..], [sqlparser::ast::Statement::Copy{values,..}] if values.is_empty())
        );
    }
    assert!(Session::parse("COPY example FROM STDIN; SELECT 1").is_err());
    assert!(Session::parse("COPY example FROM STDIN;\n1\t2\n").is_err());
    assert_eq!(
        Session::parse("SELECT 'copy;'; SELECT 'stdin' -- ;")
            .unwrap()
            .len(),
        2
    );
    assert!(Session::parse("  ; -- empty").unwrap().is_empty());
}
