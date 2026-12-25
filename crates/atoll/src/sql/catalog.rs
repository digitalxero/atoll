//! Read-only relation metadata built from the same schemas used by the binder.
use super::*;
use crate::schema::Column;
use Kind::*;
pub(super) fn schema(name: &str) -> Option<Table> {
    let columns: &[(&str, Kind)] = match name {
        "information_schema.tables" => &[
            ("table_catalog", Text),
            ("table_schema", Text),
            ("table_name", Text),
            ("table_type", Text),
            ("is_insertable_into", Text),
        ],
        "information_schema.columns" => &[
            ("table_catalog", Text),
            ("table_schema", Text),
            ("table_name", Text),
            ("column_name", Text),
            ("ordinal_position", Integer),
            ("column_default", Text),
            ("is_nullable", Text),
            ("data_type", Text),
            ("udt_name", Text),
        ],
        "pg_tables" => &[
            ("schemaname", Text),
            ("tablename", Text),
            ("tableowner", Text),
            ("tablespace", Text),
            ("hasindexes", Boolean),
            ("hasrules", Boolean),
            ("hastriggers", Boolean),
            ("rowsecurity", Boolean),
        ],
        "pg_collation" => &[
            ("oid", Integer),
            ("collname", Text),
            ("collnamespace", Integer),
        ],
        "pg_description" => &[
            ("objoid", Integer),
            ("classoid", Integer),
            ("objsubid", Integer),
            ("description", Text),
        ],
        "pg_am" => &[("oid", Integer), ("amname", Text), ("amtype", Text)],
        "pg_namespace" => &[
            ("oid", Integer),
            ("nspname", Text),
            ("nspowner", Integer),
            ("nspacl", TextArray),
        ],
        "pg_tablespace" => &[
            ("oid", Integer),
            ("spcname", Text),
            ("spcowner", Integer),
            ("spcacl", TextArray),
            ("spcoptions", TextArray),
        ],
        "pg_settings" => &[
            ("name", Text),
            ("setting", Text),
            ("source", Text),
            ("boot_val", Text),
            ("reset_val", Text),
            ("unit", Text),
            ("pending_restart", Boolean),
        ],

        "pg_class" => &[
            ("oid", Integer),
            ("relname", Text),
            ("relnamespace", Integer),
            ("relkind", Text),
            ("relowner", Integer),
            ("relpersistence", Text),
            ("relhasindex", Boolean),
            ("relispartition", Boolean),
            ("relam", Integer),
            ("reltoastrelid", Integer),
            ("relchecks", Smallint),
            ("relhasrules", Boolean),
            ("relhastriggers", Boolean),
            ("relrowsecurity", Boolean),
            ("relforcerowsecurity", Boolean),
            ("reltablespace", Integer),
            ("reloftype", Integer),
            ("relreplident", Text),
            ("relpartbound", Text),
            ("relacl", TextArray),
            ("reloptions", TextArray),
        ],
        // Built-in roles are independent. This read-only relation stays
        // empty until role membership is supported.
        "pg_auth_members" => &[
            ("oid", Integer),
            ("roleid", Integer),
            ("member", Integer),
            ("grantor", Integer),
            ("admin_option", Boolean),
            ("inherit_option", Boolean),
            ("set_option", Boolean),
        ],
        "pg_roles" => &[
            ("oid", Integer),
            ("rolname", Text),
            ("rolsuper", Boolean),
            ("rolinherit", Boolean),
            ("rolcreaterole", Boolean),
            ("rolcreatedb", Boolean),
            ("rolcanlogin", Boolean),
            ("rolconnlimit", Integer),
            ("rolvaliduntil", Timestamptz),
            ("rolreplication", Boolean),
            ("rolbypassrls", Boolean),
        ],
        "pg_index" => &[
            ("indexrelid", Integer),
            ("indrelid", Integer),
            ("indisprimary", Boolean),
            ("indisunique", Boolean),
            ("indisclustered", Boolean),
            ("indisvalid", Boolean),
            ("indisreplident", Boolean),
            ("indisready", Boolean),
            ("indkey", SmallintArray),
            ("indnkeyatts", Smallint),
            ("indnatts", Smallint),
            ("indnullsnotdistinct", Boolean),
            ("indpred", Text),
            ("indimmediate", Boolean),
            ("indislive", Boolean),
        ],
        "pg_constraint" => &[
            ("oid", Integer),
            ("conrelid", Integer),
            ("conindid", Integer),
            ("contype", Text),
            ("condeferrable", Boolean),
            ("condeferred", Boolean),
            ("conname", Text),
            ("confrelid", Integer),
            ("convalidated", Boolean),
            ("conparentid", Integer),
            ("conislocal", Boolean),
            ("coninhcount", Integer),
            ("conkey", SmallintArray),
            ("connoinherit", Boolean),
        ],
        "pg_inherits" => &[
            ("inhrelid", Integer),
            ("inhparent", Integer),
            ("inhseqno", Integer),
            ("inhdetachpending", Boolean),
        ],
        "pg_statistic_ext" => &[
            ("oid", Integer),
            ("stxrelid", Integer),
            ("stxnamespace", Integer),
            ("stxname", Text),
            ("stxkind", TextArray),
            ("stxstattarget", Integer),
        ],
        "pg_publication" => &[
            ("oid", Integer),
            ("pubname", Text),
            ("puballtables", Boolean),
            ("pubowner", Integer),
            ("pubinsert", Boolean),
            ("pubupdate", Boolean),
            ("pubdelete", Boolean),
            ("pubtruncate", Boolean),
            ("pubviaroot", Boolean),
        ],
        "pg_publication_rel" => &[
            ("oid", Integer),
            ("prpubid", Integer),
            ("prrelid", Integer),
            ("prqual", Text),
            ("prattrs", SmallintArray),
        ],
        "pg_publication_namespace" => {
            &[("oid", Integer), ("pnpubid", Integer), ("pnnspid", Integer)]
        }
        "pg_policy" => &[
            ("oid", Integer),
            ("polrelid", Integer),
            ("polname", Text),
            ("polcmd", Text),
            ("polpermissive", Boolean),
            ("polqual", Text),
            ("polwithcheck", Text),
            ("polroles", TextArray),
        ],
        "pg_attribute" => &[
            ("attrelid", Integer),
            ("attnum", Smallint),
            ("attname", Text),
            ("atttypid", Integer),
            ("atttypmod", Integer),
            ("attnotnull", Boolean),
            ("atthasdef", Boolean),
            ("attisdropped", Boolean),
            ("attcollation", Integer),
            ("attidentity", Text),
            ("attgenerated", Text),
            ("attstorage", Text),
            ("attstattarget", Integer),
            ("attcompression", Text),
            ("attinhcount", Integer),
            ("attislocal", Boolean),
            ("attlen", Smallint),
            ("attacl", TextArray),
            ("attoptions", TextArray),
            ("attfdwoptions", TextArray),
        ],
        "pg_type" => &[
            ("oid", Integer),
            ("typname", Text),
            ("typnamespace", Integer),
            ("typtype", Text),
            ("typcategory", Text),
            ("typelem", Integer),
            ("typrelid", Integer),
            ("typbasetype", Integer),
            ("typcollation", Integer),
            ("typnotnull", Boolean),
            ("typtypmod", Integer),
            ("typlen", Smallint),
            ("typarray", Integer),
            ("typowner", Integer),
            ("typacl", TextArray),
        ],
        "pg_attrdef" => &[
            ("oid", Integer),
            ("adrelid", Integer),
            ("adnum", Smallint),
            ("adbin", Text),
        ],
        "pg_database" => &[
            ("oid", Integer),
            ("datname", Text),
            ("datdba", Integer),
            ("encoding", Integer),
            ("datistemplate", Boolean),
            ("datallowconn", Boolean),
            ("datlocprovider", Text),
            ("datcollate", Text),
            ("datctype", Text),
            ("daticulocale", Text),
            ("daticurules", Text),
            ("datacl", TextArray),
            ("datlocale", Text),
            ("dattablespace", Integer),
        ],
        _ => return None,
    };
    Some(Table {
        name: name.to_string(),
        columns: columns
            .iter()
            .map(|(name, kind)| Column {
                name: name.to_string(),
                kind: *kind,
                nullable: true,
                default: None,
            })
            .collect(),
        primary_key: vec![],
        shards: 1,
        shard_by: None,
        exclude: vec![],
    })
}
fn length(kind: Kind) -> String {
    match kind {
        Boolean => 1,
        Smallint => 2,
        Integer | Real | Date => 4,
        Bigint | Double | Timestamp | Timestamptz => 8,
        Uuid => 16,
        _ => -1,
    }
    .to_string()
}
fn key_columns(t: &Table) -> Result<Cell> {
    let positions = t
        .primary_key
        .iter()
        .map(|n| t.index(n).map(|i| (i + 1).to_string()))
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(
        serde_json::to_string(&positions).map_err(|_| Fault::internal())?,
    ))
}
pub(super) fn format_type(oid: u32) -> Option<&'static str> {
    match oid {
        1005 => return Some("smallint[]"),
        1009 => return Some("text[]"),
        _ => {}
    }
    [
        Text,
        Smallint,
        Integer,
        Bigint,
        Boolean,
        Real,
        Double,
        Numeric,
        Jsonb,
        Uuid,
        Date,
        Timestamp,
        Timestamptz,
        Bytea,
    ]
    .into_iter()
    .find(|k| crate::postgres::oid(*k) == oid)
    .map(|k| datatype(k).0)
}
fn datatype(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Smallint => ("smallint", "int2"),
        Integer => ("integer", "int4"),
        Bigint => ("bigint", "int8"),
        Boolean => ("boolean", "bool"),
        Real => ("real", "float4"),
        Double => ("double precision", "float8"),
        Numeric => ("numeric", "numeric"),
        Text => ("text", "text"),
        Date => ("date", "date"),
        Timestamp => ("timestamp without time zone", "timestamp"),
        Timestamptz => ("timestamp with time zone", "timestamptz"),
        Jsonb => ("jsonb", "jsonb"),
        Uuid => ("uuid", "uuid"),
        Bytea => ("bytea", "bytea"),
        TextArray => ("ARRAY", "_text"),
        SmallintArray => ("ARRAY", "_int2"),
    }
}
/// Atoll groups share a database file. Report the committed logical bytes
/// for rows and encoded keys, excluding Raft, checkpoints and spare pages.
pub(super) async fn sizes(session: &Session) -> Result<Vec<Arc<Row>>> {
    let mut sizes = session.db.relation_sizes().await?;
    let mut result = Vec::new();
    let mut total = 0;
    for (i, name) in session.db.schemas().await?.keys().enumerate() {
        let (data, key) = sizes.remove(name).unwrap_or_default();
        total += data + key;
        for (id, relation, rows, indices) in [
            (16385 + i, name.clone(), data, key),
            (1000000 + i, format!("{name}_pkey"), key, 0),
        ] {
            result.push(Arc::new(vec![
                Some(id.to_string()),
                Some(relation),
                Some(rows.to_string()),
                Some(indices.to_string()),
                Some((rows + indices).to_string()),
            ]));
        }
    }
    result.push(Arc::new(vec![
        Some("16384".into()),
        Some(session.database.clone()),
        Some(total.to_string()),
    ]));
    Ok(result)
}

pub(super) fn pretty(bytes: i64) -> String {
    let amount = bytes.unsigned_abs();
    if amount < 10240 {
        return format!("{bytes} bytes");
    }
    let mut unit = 1024_u64;
    for suffix in ["kB", "MB", "GB", "TB", "PB"] {
        if amount < unit * 10240 - unit / 2 || suffix == "PB" {
            let rounded = (amount + unit / 2) / unit;
            return format!("{}{rounded} {suffix}", if bytes < 0 { "-" } else { "" });
        }
        unit *= 1024;
    }
    unreachable!()
}

pub(super) async fn definitions(session: &Session) -> Result<Vec<Arc<Row>>> {
    rows(
        session,
        &Table {
            name: "atoll_definitions".into(),
            columns: vec![],
            primary_key: vec![],
            exclude: vec![],
            shards: 1,
            shard_by: None,
        },
    )
    .await
}
pub(super) async fn rows(session: &Session, table: &Table) -> Result<Vec<Arc<Row>>> {
    let mut schemas = session.db.schemas().await?;
    if let Some(p) = &session.pending {
        schemas.extend(p.create.clone());
        schemas.retain(|name, _| !p.drop.contains(name));
    }
    let mut rows = vec![];
    let name = table.name.as_str();
    let s = |v: &str| Some(v.to_string());
    if name == "pg_roles" {
        for (oid, user) in [("10", "atoll"), ("11", "reader")] {
            rows.push(Arc::new(vec![
                s(oid),
                s(user),
                s("false"),
                s("false"),
                s("false"),
                s("false"),
                s("true"),
                s("-1"),
                None,
                s("false"),
                s("false"),
            ]));
        }
    }
    if name == "pg_type" {
        for kind in [
            Text,
            Smallint,
            Integer,
            Bigint,
            Boolean,
            Real,
            Double,
            Numeric,
            Jsonb,
            Uuid,
            Date,
            Timestamp,
            Timestamptz,
            Bytea,
            TextArray,
            SmallintArray,
        ] {
            let ty = crate::postgres::oid(kind);
            let category = match kind {
                Text => "S",
                Boolean => "B",
                Smallint | Integer | Bigint | Numeric | Real | Double => "N",
                Date | Timestamp | Timestamptz => "D",
                _ => "U",
            };
            rows.push(Arc::new(vec![
                Some(ty.to_string()),
                s(datatype(kind).1),
                s("11"),
                s("b"),
                s(category),
                Some(
                    match kind {
                        TextArray => "25",
                        SmallintArray => "21",
                        _ => "0",
                    }
                    .to_string(),
                ),
                s("0"),
                s("0"),
                s("0"),
                s("false"),
                s("-1"),
                Some(length(kind)),
                s(match kind {
                    Text => "1009",
                    Smallint => "1005",
                    _ => "0",
                }),
                s("10"),
                None,
            ]));
        }
    }
    if name == "pg_am" {
        rows.push(Arc::new(vec![s("7200"), s("atoll_hash"), s("i")]))
    }
    if name == "pg_namespace" {
        for (id, schema) in [
            ("2200", "public"),
            ("11", "pg_catalog"),
            ("13207", "information_schema"),
        ] {
            rows.push(Arc::new(vec![s(id), s(schema), s("10"), None]));
        }
    }
    if name == "pg_settings" {
        let boot = defaults();
        for (key, value) in &session.settings {
            let initial = boot.get(key).cloned();
            let source = if initial.as_deref() == Some(value.as_str()) {
                "default"
            } else {
                "session"
            };
            let unit = (key == "statement_timeout").then(|| "ms".to_string());
            rows.push(Arc::new(vec![
                s(key),
                s(value),
                s(source),
                initial.clone(),
                initial,
                unit,
                s("false"),
            ]));
        }
    }
    if name == "pg_tablespace" {
        rows.push(Arc::new(vec![
            s("1663"),
            s("pg_default"),
            s("10"),
            None,
            None,
        ]));
    }
    if name == "pg_database" {
        rows.push(Arc::new(vec![
            s("16384"),
            s(&session.database),
            s("10"),
            s("6"),
            s("false"),
            s("true"),
            s("c"),
            s("C"),
            s("C"),
            None,
            None,
            None,
            None,
            s("1663"),
        ]))
    }
    for (i, t) in schemas.values().enumerate() {
        match name {
            "information_schema.tables" => rows.push(Arc::new(vec![
                s(&session.database),
                s("public"),
                s(&t.name),
                s("BASE TABLE"),
                s(if session.role >= Role::Writer {
                    "YES"
                } else {
                    "NO"
                }),
            ])),
            "information_schema.columns" => {
                for (pos, c) in t.columns.iter().enumerate() {
                    let (ty, udt) = datatype(c.kind);
                    rows.push(Arc::new(vec![
                        s(&session.database),
                        s("public"),
                        s(&t.name),
                        s(&c.name),
                        Some((pos + 1).to_string()),
                        c.default.clone(),
                        s(if c.nullable { "YES" } else { "NO" }),
                        s(ty),
                        s(udt),
                    ]));
                }
            }
            "pg_tables" => rows.push(Arc::new(vec![
                s("public"),
                s(&t.name),
                s("atoll"),
                None,
                s("true"),
                s("false"),
                s("false"),
                s("false"),
            ])),
            "pg_index" => rows.push(Arc::new(vec![
                Some((1000000 + i).to_string()),
                Some((16385 + i).to_string()),
                s("true"),
                s("true"),
                s("false"),
                s("true"),
                s("false"),
                s("true"),
                key_columns(t)?,
                Some(t.primary_key.len().to_string()),
                Some(t.primary_key.len().to_string()),
                s("false"),
                None,
                s("true"),
                s("true"),
            ])),
            "pg_constraint" => rows.push(Arc::new(vec![
                Some((2000000 + i).to_string()),
                Some((16385 + i).to_string()),
                Some((1000000 + i).to_string()),
                s("p"),
                s("false"),
                s("false"),
                Some(format!("{}_pkey", t.name)),
                s("0"),
                s("true"),
                s("0"),
                s("true"),
                s("0"),
                key_columns(t)?,
                s("false"),
            ])),
            "pg_class" => {
                for (oid, rel, kind, hasindex, am) in [
                    (16385 + i, t.name.clone(), "r", "true", "0"),
                    (
                        1000000 + i,
                        format!("{}_pkey", t.name),
                        "i",
                        "false",
                        "7200",
                    ),
                ] {
                    rows.push(Arc::new(vec![
                        Some(oid.to_string()),
                        s(&rel),
                        s("2200"),
                        s(kind),
                        s("10"),
                        s("p"),
                        s(hasindex),
                        s("false"),
                        s(am),
                        s("0"),
                        s("0"),
                        s("false"),
                        s("false"),
                        s("false"),
                        s("false"),
                        s("0"),
                        s("0"),
                        s("d"),
                        None,
                        None,
                        None,
                    ]));
                }
            }
            "atoll_definitions" => {
                let cols = t.primary_key.join(", ");
                rows.push(Arc::new(vec![Some((16385 + i).to_string()), s(&t.name)]));
                let mut index = vec![
                    Some((1000000 + i).to_string()),
                    Some(format!(
                        "CREATE UNIQUE INDEX {}_pkey ON public.{} USING atoll_hash ({cols})",
                        t.name, t.name
                    )),
                ];
                index.extend(t.primary_key.iter().cloned().map(Some));
                rows.push(Arc::new(index));
                rows.push(Arc::new(vec![
                    Some((2000000 + i).to_string()),
                    Some(format!("PRIMARY KEY ({cols})")),
                ]));
            }
            "pg_attribute" | "pg_attrdef" => {
                for (pos, c) in t.columns.iter().enumerate() {
                    let rel = Some((16385 + i).to_string());
                    let seq = Some((pos + 1).to_string());
                    if name == "pg_attribute" {
                        let attribute = vec![
                            rel,
                            seq,
                            s(&c.name),
                            Some(crate::postgres::oid(c.kind).to_string()),
                            s("-1"),
                            Some((!c.nullable).to_string()),
                            Some(c.default.is_some().to_string()),
                            s("false"),
                            s("0"),
                            s(""),
                            s(""),
                            s("p"),
                            s("-1"),
                            s(""),
                            s("0"),
                            s("true"),
                            Some(length(c.kind)),
                            None,
                            None,
                            None,
                        ];
                        if let Some(part) = t.primary_key.iter().position(|k| k == &c.name) {
                            let mut column = attribute.clone();
                            column[0] = Some((1000000 + i).to_string());
                            column[1] = Some((part + 1).to_string());
                            column[6] = s("false");
                            rows.push(Arc::new(column));
                        }
                        rows.push(Arc::new(attribute));
                    } else if let Some(v) = &c.default {
                        rows.push(Arc::new(vec![
                            Some((65536 + i * 256 + pos).to_string()),
                            rel,
                            seq,
                            s(v),
                        ]));
                    }
                }
            }
            _ => {}
        }
    }
    debug_assert!(
        name == "atoll_definitions" || rows.iter().all(|r| r.len() == table.columns.len())
    );
    Ok(rows)
}
