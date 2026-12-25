use super::expr::{Binder, sql_type};
use super::*;
use crate::schema::Column;
use sqlparser::ast::{
    ColumnOption, CopyLegacyCsvOption, CopyLegacyOption, CopyOption, CopySource, CopyTarget,
    TableConstraint,
};

pub(super) fn indices(t: &Table, columns: &[Ident]) -> Result<Vec<usize>> {
    if columns.is_empty() {
        return Ok((0..t.columns.len()).collect());
    }
    let mut seen = BTreeSet::new();
    columns
        .iter()
        .map(|n| {
            let i = t.index(&ident(n))?;
            if !seen.insert(i) {
                return Err(Fault::new("42701", "column specified twice"));
            }
            Ok(i)
        })
        .collect()
}
pub(super) async fn prepare(
    session: &Session,
    stmt: Statement,
    hints: Vec<Option<Kind>>,
) -> Result<Prepared> {
    use Statement::*;
    if hints.len() > 4096 {
        return Err(Fault::too_large());
    }
    let mut b = Binder {
        params: hints,
        ..Binder::default()
    };
    let mut fields = vec![];
    let plan = match stmt {
        Query(q) => {
            let (query, columns) = query::Select::bind(session, &q, &mut b).await?;
            fields = columns;
            Plan::Read(Box::new(query))
        }
        Insert(_) | Update { .. } | Delete(_) => {
            session.writable()?;
            let (change, columns) = mutation::Mutation::bind(session, &stmt, &mut b).await?;
            fields = columns;
            Plan::Change(Box::new(change))
        }
        CreateTable(c) => {
            session.writable()?;
            Plan::Create(schema(&c)?, c.if_not_exists)
        }
        Drop {
            object_type: ast::ObjectType::Table,
            names,
            if_exists,
            cascade: false,
            temporary: false,
            purge: false,
            ..
        } if names.len() == 1 => {
            session.writable()?;
            Plan::Drop(name(&names[0])?, if_exists)
        }
        Copy {
            source,
            target,
            to,
            options,
            legacy_options,
            values,
        } => {
            if !values.is_empty()
                || !matches!(
                    (to, target),
                    (true, CopyTarget::Stdout) | (false, CopyTarget::Stdin)
                )
            {
                return Err(Fault::unsupported(
                    "use COPY FROM STDIN or TO STDOUT without inline data",
                ));
            }
            if !to {
                session.writable()?
            }
            let (t, columns, query) = match source {
                CopySource::Table {
                    table_name,
                    columns,
                } => {
                    let t = session.schema(&name(&table_name)?).await?;
                    if !to && catalog::schema(&t.name).is_some() {
                        return Err(read_only());
                    }
                    let indices = indices(&t, &columns)?;
                    (t, indices, None)
                }
                CopySource::Query(q) if to => {
                    let (query, fields) = query::Select::bind(session, &q, &mut b).await?;
                    let columns = fields
                        .into_iter()
                        .map(|f| Column {
                            name: f.name,
                            kind: f.kind,
                            nullable: true,
                            default: None,
                        })
                        .collect::<Vec<_>>();
                    let indices = (0..columns.len()).collect();
                    (
                        Arc::new(Table {
                            name: "copy".into(),
                            columns,
                            primary_key: vec![],
                            exclude: vec![],
                            shards: 1,
                            shard_by: None,
                        }),
                        indices,
                        Some(Arc::new(query)),
                    )
                }
                _ => return Err(Fault::unsupported("COPY FROM query")),
            };
            let (mut format, mut header, mut delimiter, mut null) =
                (CopyFormat::Text, false, None, None);
            for opt in options {
                match opt {
                    CopyOption::Format(n) => {
                        format = match ident(&n).as_str() {
                            "csv" => CopyFormat::Csv,
                            "binary" => CopyFormat::Binary,
                            "text" => CopyFormat::Text,
                            _ => return Err(Fault::invalid("unknown COPY format")),
                        }
                    }
                    CopyOption::Delimiter(d) => delimiter = Some(d),
                    CopyOption::Null(n) => null = Some(n),
                    CopyOption::Header(v) => header = v,
                    CopyOption::Encoding(e) if e.eq_ignore_ascii_case("UTF8") => {}
                    _ => return Err(Fault::unsupported("COPY option")),
                }
            }
            for opt in legacy_options {
                match opt {
                    CopyLegacyOption::Binary => format = CopyFormat::Binary,
                    CopyLegacyOption::Csv(args) => {
                        format = CopyFormat::Csv;
                        for arg in args {
                            if matches!(arg, CopyLegacyCsvOption::Header) {
                                header = true
                            } else {
                                return Err(Fault::unsupported("CSV option"));
                            }
                        }
                    }
                    CopyLegacyOption::Delimiter(d) => delimiter = Some(d),
                    CopyLegacyOption::Header => header = true,
                    CopyLegacyOption::Null(n) => null = Some(n),
                    _ => return Err(Fault::unsupported("COPY option")),
                }
            }
            if format == CopyFormat::Binary && (header || delimiter.is_some() || null.is_some()) {
                return Err(Fault::invalid("binary COPY cannot use text options"));
            }
            let csv = format == CopyFormat::Csv;
            let delimiter = delimiter.unwrap_or(if csv { ',' } else { '\t' });
            let null = null.unwrap_or_else(|| if csv { String::new() } else { "\\N".into() });
            if !delimiter.is_ascii()
                || matches!(delimiter, '\r' | '\n' | '\0' | '\\' | '"')
                || null.contains([delimiter, '\r', '\n', '\0'])
            {
                return Err(Fault::invalid("invalid COPY delimiter or null marker"));
            }
            Plan::Copy(CopyPlan {
                query,
                table: t,
                columns,
                input: !to,
                delimiter: delimiter as u8,
                null,
                format,
                header,
            })
        }
        ShowVariable { ref variable } => {
            fields.push(Field {
                name: variable.iter().map(ident).collect::<Vec<_>>().join("_"),
                kind: Kind::Text,
            });
            Plan::Control(Box::new(stmt))
        }
        StartTransaction { .. }
        | Commit { .. }
        | Rollback { .. }
        | ReleaseSavepoint { .. }
        | Savepoint { .. }
        | Set(_)
        | LISTEN { .. }
        | UNLISTEN { .. }
        | NOTIFY { .. }
        | Discard { .. } => Plan::Control(Box::new(stmt)),
        _ => {
            return Err(Fault::unsupported(
                "statement is not supported in this preview",
            ));
        }
    };
    Ok(Prepared {
        params: b.finish()?,
        fields,
        plan,
    })
}
fn schema(c: &ast::CreateTable) -> Result<Table> {
    if c.or_replace
        || c.temporary
        || c.external
        || c.dynamic
        || c.global.is_some()
        || c.transient
        || c.volatile
        || c.iceberg
        || c.query.is_some()
        || !matches!(c.table_options, ast::CreateTableOptions::None)
        || c.like.is_some()
        || c.clone.is_some()
        || c.inherits.is_some()
        || c.on_commit.is_some()
        || c.partition_by.is_some()
        || c.order_by.is_some()
        || c.primary_key.is_some()
        || c.cluster_by.is_some()
        || c.without_rowid
        || c.strict
    {
        return Err(Fault::unsupported("CREATE TABLE options"));
    }
    let mut table = Table {
        name: name(&c.name)?,
        columns: Vec::new(),
        primary_key: vec![],
        shards: 1,
        shard_by: None,
        exclude: vec![],
    };
    for col in &c.columns {
        let mut column = Column {
            name: ident(&col.name),
            kind: sql_type(&col.data_type)?,
            nullable: true,
            default: None,
        };
        let mut default = false;
        for option in &col.options {
            match &option.option {
                ColumnOption::Null => column.nullable = true,
                ColumnOption::NotNull => column.nullable = false,
                ColumnOption::Default(e) if !default => {
                    default = true;
                    let mut binder = Binder::default();
                    let term = binder.bind(e, Some(column.kind))?.cast(column.kind);
                    if !binder.params.is_empty()
                        || !matches!(
                            e,
                            ast::Expr::Value(_)
                                | ast::Expr::UnaryOp { .. }
                                | ast::Expr::TypedString(_)
                        )
                    {
                        return Err(Fault::unsupported("only constant defaults are supported"));
                    }
                    column.default = term.eval(
                        &Eval {
                            relations: Default::default(),
                            args: &[],
                            now: now(),
                            user: "",
                            database: "",
                            pid: 0,
                        },
                        &[],
                        None,
                    )?;
                }
                ColumnOption::Unique {
                    is_primary: true,
                    characteristics: None,
                } if table.primary_key.is_empty() => table.primary_key.push(column.name.clone()),
                _ => {
                    return Err(Fault::unsupported(
                        "column constraint or multiple primary keys",
                    ));
                }
            }
        }
        table.columns.push(column);
    }
    for constraint in &c.constraints {
        match constraint {
            TableConstraint::PrimaryKey {
                columns,
                characteristics: None,
                index_options,
                index_type: None,
                ..
            } if table.primary_key.is_empty() && index_options.is_empty() => {
                for col in columns {
                    let ast::Expr::Identifier(n) = &col.column.expr else {
                        return Err(Fault::unsupported("expression key"));
                    };
                    if col.operator_class.is_some()
                        || col.column.options.asc.is_some()
                        || col.column.options.nulls_first.is_some()
                    {
                        return Err(Fault::unsupported("key ordering"));
                    }
                    table.primary_key.push(ident(n));
                }
            }
            _ => {
                return Err(Fault::unsupported(
                    "table constraint or multiple primary keys",
                ));
            }
        }
    }
    for c in &mut table.columns {
        if table.primary_key.contains(&c.name) {
            c.nullable = false;
        }
    }
    table.validate()?;
    Ok(table)
}
