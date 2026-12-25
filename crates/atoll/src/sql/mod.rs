//! A single PostgreSQL session owns its bindings, transaction overlay and
//! savepoints. Commit uses the same placement checks and Raft log as HTTPS.
mod bind;
mod catalog;
mod expr;
mod mutation;
mod query;
mod set_function;
mod subquery;

use crate::{
    config::Role,
    engine::{Action, Batch, Cursor, Database, Transaction},
    error::{Fault, Result},
    schema::{Cell, Kind, MAX_COMMAND, MAX_RESULT, Row, Table},
};
use chrono::Utc;
use expr::{Eval, Term};
use serde::Serialize;
use sqlparser::{
    ast::{self, Ident, ObjectName, Statement},
    dialect::PostgreSqlDialect,
    parser::Parser,
    tokenizer::{Token, Tokenizer},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

type Output = Vec<(Field, Term)>;
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
}
#[derive(Clone, Debug)]
pub struct QueryResult {
    pub tag: String,
    pub fields: Vec<Field>,
    pub rows: Vec<Row>,
    pub affected: u64,
}
impl QueryResult {
    fn command(tag: &str) -> Self {
        Self {
            tag: tag.into(),
            fields: vec![],
            rows: vec![],
            affected: 0,
        }
    }
    pub fn json(&self) -> serde_json::Value {
        use serde_json::{Value, json};
        let rows = self
            .rows
            .iter()
            .map(|row| {
                Value::Array(
                    self.fields
                        .iter()
                        .zip(row)
                        .map(|(f, c)| f.kind.json(c))
                        .collect(),
                )
            })
            .collect::<Vec<_>>();
        json!({"tag":self.tag,"columns":self.fields,"rows":rows,"affected":self.affected})
    }
}
fn checked_result(fields: &[Field], rows: &[Row]) -> Result<()> {
    let mut total = 0;
    for row in rows {
        if row.len() != fields.len() {
            return Err(Fault::internal());
        }
        total += row
            .iter()
            .map(|c| c.as_ref().map_or(4, |v| 4 + v.len()))
            .sum::<usize>();
        if total > MAX_RESULT {
            return Err(Fault::too_large());
        }
    }
    Ok(())
}
fn ident(name: &Ident) -> String {
    if name.quote_style.is_some() {
        name.value.clone()
    } else {
        name.value.to_ascii_lowercase()
    }
}
fn name(name: &ObjectName) -> Result<String> {
    let parts = name
        .0
        .iter()
        .map(|p| {
            p.as_ident()
                .map(ident)
                .ok_or_else(|| Fault::unsupported("dynamic identifier"))
        })
        .collect::<Result<Vec<_>>>()?;
    match parts.as_slice() {
        [n] => Ok(n.clone()),
        [schema, n] if schema == "public" || schema == "pg_catalog" => Ok(n.clone()),
        [schema, n] if schema == "information_schema" => Ok(format!("{schema}.{n}")),
        _ => Err(Fault::new("3F000", "unknown schema")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFormat {
    Text,
    Csv,
    Binary,
}
#[derive(Clone)]
pub struct CopyPlan {
    query: Option<Arc<query::Select>>,
    pub table: Arc<Table>,
    pub columns: Vec<usize>,
    pub input: bool,
    pub format: CopyFormat,
    pub delimiter: u8,
    pub null: String,
    pub header: bool,
}
pub struct Prepared {
    pub params: Vec<Kind>,
    pub fields: Vec<Field>,
    plan: Plan,
}
enum Plan {
    Read(Box<query::Select>),
    Change(Box<mutation::Mutation>),
    Create(Table, bool),
    Drop(String, bool),
    Copy(CopyPlan),
    Control(Box<Statement>),
}
impl Prepared {
    pub fn copy(&self) -> Option<&CopyPlan> {
        if let Plan::Copy(p) = &self.plan {
            Some(p)
        } else {
            None
        }
    }
    pub fn operation(&self) -> &'static str {
        match &self.plan {
            Plan::Read(_) => "postgres.read",
            Plan::Control(_) => "postgres.transaction",
            Plan::Copy(_) => "postgres.copy",
            _ => "postgres.write",
        }
    }
    pub fn native_allowed(&self) -> bool {
        matches!(
            self.plan,
            Plan::Read(_) | Plan::Change(_) | Plan::Create(..) | Plan::Drop(..)
        )
    }
    pub fn transaction_control(&self) -> bool {
        matches!(&self.plan,Plan::Control(s) if matches!(s.as_ref(),Statement::StartTransaction{..}|Statement::Commit{..}|Statement::Rollback{..}))
    }
}
#[derive(Clone)]
pub enum Signal {
    Listen(String),
    Unlisten(String),
    Notify(String, String),
    Discard,
}
#[derive(Default, Clone)]
struct Pending {
    observed: Cursor,
    /// Set only while the sole observation is a plain insert's key lookup.
    /// Any additional read or mutation needs the group revision again.
    only_insert: Option<Arc<Table>>,
    batches: Vec<Batch>,
    create: BTreeMap<String, Arc<Table>>,
    drop: BTreeSet<String>,
    signals: Vec<Signal>,
    read_only: bool,
    bytes: usize,
}
impl Pending {
    fn dirty(&self) -> bool {
        !self.batches.is_empty() || !self.create.is_empty() || !self.drop.is_empty()
    }
    fn observe(&mut self, group: u64, revision: u64) -> Result<()> {
        self.only_insert = None;
        if self
            .observed
            .insert(group, revision)
            .is_some_and(|old| old != revision)
        {
            return Err(Fault::conflict());
        }
        if self.dirty() && self.observed.len() > 1 {
            return Err(cross_group());
        }
        Ok(())
    }
}
fn cross_group() -> Fault {
    Fault::unsupported("a read/write transaction must stay in one replication group")
}
fn read_only() -> Fault {
    Fault::new("25006", "read-only session or transaction")
}
fn aborted() -> Fault {
    Fault::new("25P02", "transaction is aborted, roll back first")
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}
type Settings = BTreeMap<String, String>;
pub struct Session {
    db: Arc<Database>,
    role: Role,
    pid: i32,
    database: String,
    user: String,
    pending: Option<Pending>,
    failed: bool,
    started: String,
    savepoints: Vec<(String, Pending, Settings)>,
    settings: Settings,
    original: Option<Settings>,
    signals: Vec<Signal>,
}
impl Session {
    pub fn new(db: Arc<Database>, role: Role, pid: i32, database: &str) -> Self {
        let user = if role >= Role::Writer {
            "atoll"
        } else {
            "reader"
        }
        .to_owned();
        Self {
            db,
            role,
            pid,
            database: database.to_owned(),
            user,
            pending: None,
            failed: false,
            started: now(),
            savepoints: vec![],
            settings: defaults(),
            original: None,
            signals: vec![],
        }
    }
    pub fn in_transaction(&self) -> bool {
        self.pending.is_some()
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn fail(&mut self) {
        if self.pending.is_some() {
            self.failed = true;
        }
    }
    pub fn take_signals(&mut self) -> Vec<Signal> {
        std::mem::take(&mut self.signals)
    }
    pub fn statement_timeout(&self) -> Option<Duration> {
        self.settings
            .get("statement_timeout")
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .map(Duration::from_millis)
    }
    pub fn begin(&mut self, read_only: bool) {
        if self.pending.is_none() {
            self.pending = Some(Pending {
                read_only,
                ..Default::default()
            });
            self.original = Some(self.settings.clone());
            self.started = now();
        }
    }
    pub fn rollback(&mut self) {
        self.pending = None;
        self.failed = false;
        self.savepoints.clear();
        if let Some(original) = self.original.take() {
            self.settings = original;
        }
    }
    pub async fn commit(&mut self) -> Result<()> {
        if self.failed {
            self.rollback();
            return Ok(());
        }
        let Some(mut pending) = self.pending.take() else {
            return Ok(());
        };
        self.savepoints.clear();
        if pending.dirty() {
            if pending.observed.len() != 1 {
                self.rollback();
                return Err(cross_group());
            }
            let (&group, &revision) = pending
                .observed
                .first_key_value()
                .ok_or_else(Fault::internal)?;
            let tx = if let Some(schema) = pending.only_insert
                && pending.batches.len() == 1
                && pending.drop.is_empty()
                && pending.create.is_empty()
            {
                let batch = pending.batches.pop().ok_or_else(Fault::internal)?;
                self.insert_transaction(schema, batch)
            } else {
                let action = if pending.create.is_empty() && pending.drop.is_empty() {
                    Action::Apply(pending.batches)
                } else {
                    Action::Schema {
                        create: pending
                            .create
                            .into_values()
                            .map(Arc::unwrap_or_clone)
                            .collect(),
                        drop: pending.drop.into_iter().collect(),
                        batches: pending.batches,
                    }
                };
                Transaction {
                    id: Uuid::new_v4(),
                    expect: Some(revision),
                    action,
                }
            };
            if let Err(error) = self.commit_group(group, tx).await {
                self.rollback();
                return Err(error);
            }
        }
        self.original = None;
        self.signals.extend(pending.signals);
        Ok(())
    }
    fn insert_transaction(&self, schema: Arc<Table>, batch: Batch) -> Transaction {
        // The state machine checks every primary key atomically at apply
        // time. An unrelated row change cannot invalidate a plain insert.
        // SQL-created tables can additionally be dropped and rebound.
        if self.db.layout.schemas.contains_key(&schema.name) {
            Transaction::write(vec![batch])
        } else {
            Transaction {
                id: Uuid::new_v4(),
                expect: None,
                action: Action::InsertIfSchema { schema, batch },
            }
        }
    }
    async fn commit_group(&self, group: u64, tx: Transaction) -> Result<()> {
        if self.db.validate(&tx).await? != group {
            return Err(cross_group());
        }
        self.db.commit(tx).await?;
        Ok(())
    }
    fn writable(&self) -> Result<()> {
        if self.role < Role::Writer || self.pending.as_ref().is_some_and(|t| t.read_only) {
            Err(read_only())
        } else {
            Ok(())
        }
    }
    async fn schema(&self, relation: &str) -> Result<Arc<Table>> {
        if let Some(t) = &self.pending {
            if t.drop.contains(relation) {
                return Err(Fault::unknown_table());
            }
            if let Some(schema) = t.create.get(relation) {
                return Ok(schema.clone());
            }
        }
        if let Some(schema) = catalog::schema(relation) {
            return Ok(Arc::new(schema));
        }
        self.db.schema(relation).await
    }
    pub fn parse(sql: &str) -> Result<Vec<Statement>> {
        if sql.len() > 256 * 1024 || sql.contains('\0') {
            return Err(Fault::too_large());
        }
        // sqlparser expects an explicit terminator before COPY's stdin payload.
        let sql = sql.trim_start();
        let sql = if sql
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("table"))
            && sql.as_bytes().get(5).is_some_and(u8::is_ascii_whitespace)
        {
            format!("SELECT * FROM {}\n;", &sql[5..])
        } else {
            format!("{sql}\n;")
        };
        let dialect = PostgreSqlDialect {};
        use sqlparser::keywords::Keyword as Kw;
        let mut tokens = Tokenizer::new(&dialect, &sql)
            .tokenize_with_location()
            .map_err(|_| Fault::syntax("invalid SQL token"))?;
        // A string of left-associative operators can build a deep tree without
        // entering the parser recursively. Bound it before binding or visiting it.
        if tokens.len() > 32768 {
            return Err(Fault::too_large());
        }
        // A client may already supply a final semicolon (pgx does for
        // binary COPY). sqlparser treats *everything* after that terminator
        // as inline TSV, including our synthetic newline or a second query.
        // Keep one terminator and require a separate wire CopyData stream.
        let terminator = tokens
            .pop()
            .filter(|t| t.token == Token::SemiColon)
            .ok_or_else(|| Fault::syntax("expected end of SQL input"))?;
        while tokens
            .last()
            .is_some_and(|t| matches!(t.token, Token::Whitespace(_) | Token::SemiColon))
        {
            tokens.pop();
        }
        let mut copy = false;
        let mut stdin = false;
        for token in &tokens {
            match &token.token {
                Token::Word(w) if w.keyword == Kw::COPY => copy = true,
                Token::Word(w) if copy && w.keyword == Kw::STDIN => stdin = true,
                Token::SemiColon if stdin => {
                    return Err(Fault::unsupported(
                        "COPY FROM STDIN must end the query and use wire data",
                    ));
                }
                Token::SemiColon => copy = false,
                _ => {}
            }
        }
        tokens.push(terminator);
        let mut depth = 0_usize;
        let mut operators = 0;
        for token in &tokens {
            match &token.token {
                Token::LParen | Token::LBracket => depth += 1,
                Token::RParen | Token::RBracket => depth = depth.saturating_sub(1),
                Token::SemiColon => operators = 0,
                Token::Word(w)
                    if matches!(
                        w.keyword,
                        Kw::AND
                            | Kw::OR
                            | Kw::UNION
                            | Kw::INTERSECT
                            | Kw::EXCEPT
                            | Kw::NOT
                            | Kw::CASE
                            | Kw::IS
                            | Kw::LIKE
                            | Kw::IN
                            | Kw::BETWEEN
                    ) =>
                {
                    operators += 1
                }
                Token::Word(_)
                | Token::Number(..)
                | Token::Comma
                | Token::Whitespace(_)
                | Token::SingleQuotedString(_)
                | Token::Placeholder(_)
                | Token::Period => (),
                _ => operators += 1,
            }
            if depth > 48 || operators > 192 {
                return Err(Fault::too_large());
            }
        }
        let mut parser = Parser::new(&dialect)
            .with_recursion_limit(64)
            .with_tokens_with_locations(tokens);
        let statements = parser
            .parse_statements()
            .map_err(|e| Fault::syntax(e.to_string()))?;
        if statements.len() > 1024 {
            return Err(Fault::too_large());
        }
        Ok(statements)
    }
    pub async fn prepare(&self, stmt: Statement, hints: Vec<Option<Kind>>) -> Result<Prepared> {
        if self.failed && !matches!(stmt, Statement::Commit { .. } | Statement::Rollback { .. }) {
            return Err(aborted());
        }
        bind::prepare(self, stmt, hints).await
    }
    pub async fn execute(&mut self, prepared: &Prepared, args: &[Cell]) -> Result<QueryResult> {
        let result = self.execute_inner(prepared, args).await;
        if result.is_err() {
            self.fail();
        }
        result
    }
    async fn execute_inner(&mut self, prepared: &Prepared, args: &[Cell]) -> Result<QueryResult> {
        if (self.failed
            && !matches!(&prepared.plan,Plan::Control(stmt) if matches!(stmt.as_ref(),Statement::Commit{..}|Statement::Rollback{..})))
            || self.role < Role::Reader
        {
            return Err(aborted());
        }
        if args.len() != prepared.params.len() {
            return Err(Fault::new("08P01", "wrong parameter count"));
        }
        for (v, kind) in args.iter().zip(&prepared.params) {
            if let Some(s) = v
                && kind.canonical(s)? != *s
            {
                return Err(Fault::invalid("noncanonical argument"));
            }
        }
        let (user, database) = (self.user.clone(), self.database.clone());
        let ctx = Eval {
            relations: Default::default(),
            args,
            now: if self.in_transaction() {
                self.started.clone()
            } else {
                now()
            },
            user: &user,
            database: &database,
            pid: self.pid,
        };
        let output = match &prepared.plan {
            Plan::Read(plan) => self.query(plan, &ctx, &prepared.fields).await?,
            Plan::Change(change) => self.change(change, &ctx, &prepared.fields).await?,
            Plan::Create(table, if_missing) => {
                self.ddl(&table.name, Some(table), *if_missing).await?
            }
            Plan::Drop(name, if_exists) => self.ddl(name, None, *if_exists).await?,
            Plan::Control(s) => self.control(s).await?,
            Plan::Copy(_) => {
                return Err(Fault::unsupported("COPY requires a PostgreSQL connection"));
            }
        };
        checked_result(&output.fields, &output.rows)?;
        Ok(output)
    }
    async fn ddl(
        &mut self,
        name: &str,
        create: Option<&Table>,
        allow_existing: bool,
    ) -> Result<QueryResult> {
        self.writable()?;
        if catalog::schema(name).is_some() {
            return Err(Fault::unsupported("system catalog is read only"));
        }
        let implicit = !self.in_transaction();
        if implicit {
            self.begin(false)
        }
        let result = self.stage_ddl(name, create, allow_existing).await;
        if implicit {
            if result.is_ok() {
                self.commit().await?
            } else {
                self.rollback()
            }
        }
        result
    }
    async fn stage_ddl(
        &mut self,
        name: &str,
        create: Option<&Table>,
        allow_existing: bool,
    ) -> Result<QueryResult> {
        let version = self.db.revision(1).await?;
        let exists = match self.schema(name).await {
            Ok(_) => true,
            Err(e) if e.code == "42P01" => false,
            Err(e) => return Err(e),
        };
        let tx = self.pending.as_mut().ok_or_else(Fault::internal)?;
        tx.observe(1, version)?;
        if tx.observed.len() != 1 {
            return Err(cross_group());
        }
        let tag = if let Some(schema) = create {
            if exists && !allow_existing {
                return Err(Fault::new("42P07", "table already exists"));
            }
            if !exists {
                if tx.drop.contains(name) {
                    return Err(Fault::unsupported(
                        "recreate a dropped table in a new transaction",
                    ));
                }
                tx.create.insert(name.into(), Arc::new(schema.clone()));
            }
            "CREATE TABLE"
        } else {
            if self.db.layout.schemas.contains_key(name) {
                return Err(Fault::unsupported("topology tables cannot be dropped"));
            }
            if !exists && !allow_existing {
                return Err(Fault::unknown_table());
            }
            if exists {
                if tx.create.remove(name).is_none() {
                    tx.drop.insert(name.into());
                }
                tx.batches.retain(|b| b.table != name);
            }
            "DROP TABLE"
        };
        Ok(QueryResult::command(tag))
    }
    async fn control(&mut self, stmt: &Statement) -> Result<QueryResult> {
        use Statement::*;
        let tag = match stmt {
            StartTransaction {
                modes,
                statements,
                modifier: None,
                ..
            } if statements.is_empty() => {
                let ro = modes.iter().any(|m| {
                    matches!(
                        m,
                        ast::TransactionMode::AccessMode(ast::TransactionAccessMode::ReadOnly)
                    )
                });
                self.begin(ro);
                "BEGIN"
            }
            Commit { chain, .. } => {
                let failed = self.failed;
                self.commit().await?;
                if *chain {
                    self.begin(false)
                }
                if failed { "ROLLBACK" } else { "COMMIT" }
            }
            Rollback {
                chain,
                savepoint: None,
            } => {
                self.rollback();
                if *chain {
                    self.begin(false)
                }
                "ROLLBACK"
            }
            Savepoint { name } => {
                if self.savepoints.len() >= 64 {
                    return Err(Fault::too_large());
                }
                let snapshot = self.pending.as_ref().ok_or_else(no_transaction)?.clone();
                self.savepoints
                    .push((ident(name), snapshot, self.settings.clone()));
                "SAVEPOINT"
            }
            Rollback {
                savepoint: Some(name),
                ..
            }
            | ReleaseSavepoint { name } => {
                let name = ident(name);
                let pos = self
                    .savepoints
                    .iter()
                    .rposition(|(n, _, _)| *n == name)
                    .ok_or_else(|| Fault::new("3B001", "unknown savepoint"))?;
                if matches!(stmt, ReleaseSavepoint { .. }) {
                    self.savepoints.truncate(pos);
                    "RELEASE"
                } else {
                    self.pending = Some(self.savepoints[pos].1.clone());
                    self.settings = self.savepoints[pos].2.clone();
                    self.failed = false;
                    self.savepoints.truncate(pos + 1);
                    "ROLLBACK"
                }
            }
            ShowVariable { variable } => {
                let key = variable.iter().map(ident).collect::<Vec<_>>().join("_");
                let value = if key == "transaction_read_only" {
                    if self.writable().is_err() {
                        "on".into()
                    } else {
                        "off".into()
                    }
                } else {
                    self.settings
                        .get(&key)
                        .cloned()
                        .ok_or_else(|| Fault::new("42704", "unknown setting"))?
                };
                return Ok(QueryResult {
                    tag: "SHOW".into(),
                    fields: vec![Field {
                        name: key,
                        kind: Kind::Text,
                    }],
                    rows: vec![vec![Some(value)]],
                    affected: 1,
                });
            }
            Set(set) => {
                self.setting(set)?;
                "SET"
            }
            Discard {
                object_type: ast::DiscardObject::ALL,
            } => {
                if self.in_transaction() {
                    return Err(Fault::new("25001", "DISCARD ALL inside transaction"));
                }
                self.settings = defaults();
                self.signals.push(Signal::Discard);
                "DISCARD ALL"
            }
            LISTEN { channel } => {
                self.signal(Signal::Listen(ident(channel)))?;
                "LISTEN"
            }
            UNLISTEN { channel } => {
                self.signal(Signal::Unlisten(ident(channel)))?;
                "UNLISTEN"
            }
            NOTIFY { channel, payload } => {
                self.writable()?;
                let payload = payload.clone().unwrap_or_default();
                if payload.len() >= 8000 {
                    return Err(Fault::too_large());
                }
                self.signal(Signal::Notify(ident(channel), payload))?;
                "NOTIFY"
            }
            _ => return Err(Fault::unsupported("unsupported session command")),
        };
        Ok(QueryResult::command(tag))
    }
    fn signal(&mut self, signal: Signal) -> Result<()> {
        let out = if let Some(tx) = self.pending.as_mut() {
            &mut tx.signals
        } else {
            &mut self.signals
        };
        if out.len() >= 256 {
            return Err(Fault::too_large());
        }
        out.push(signal);
        Ok(())
    }
    fn setting(&mut self, set: &ast::Set) -> Result<()> {
        use ast::Set::*;
        let (key, value) = match set {
            SingleAssignment {
                scope: None,
                variable,
                values,
                ..
            } if !values.is_empty() => (
                name(variable)?,
                values
                    .iter()
                    .map(|v| v.to_string().trim_matches('\'').to_owned())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            SetTimeZone {
                local: false,
                value,
            } => (
                "timezone".into(),
                value.to_string().trim_matches('\'').into(),
            ),
            SetNames { charset_name, .. } => ("client_encoding".into(), ident(charset_name)),
            SetTransaction {
                modes,
                session: false,
                snapshot: None,
            } => {
                let tx = self.pending.as_mut().ok_or_else(no_transaction)?;
                for mode in modes {
                    if let ast::TransactionMode::AccessMode(access) = mode {
                        if tx.dirty() {
                            return Err(Fault::new("25001", "transaction already has writes"));
                        }
                        tx.read_only = matches!(access, ast::TransactionAccessMode::ReadOnly);
                    }
                }
                return Ok(());
            }
            _ => return Err(Fault::unsupported("SET option")),
        };
        let lower = value.to_ascii_lowercase();
        let value = match key.as_str() {
            "application_name" if value.len() <= 256 => value,
            "search_path"
                if matches!(
                    lower.as_str(),
                    "public" | "pg_catalog, public" | "public, pg_catalog" | "\"$user\", public"
                ) =>
            {
                value
            }
            "statement_timeout" => {
                let (number, mult) = if let Some(s) = lower.strip_suffix("ms") {
                    (s, 1)
                } else if let Some(s) = lower.strip_suffix('s') {
                    (s, 1000)
                } else {
                    (lower.as_str(), 1)
                };
                number
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .and_then(|n| n.checked_mul(mult))
                    .filter(|n| *n <= 86_400_000)
                    .ok_or_else(|| Fault::invalid("invalid statement timeout"))?
                    .to_string()
            }
            "timezone" if matches!(lower.as_str(), "utc" | "etc/utc" | "gmt" | "0") => "UTC".into(),
            "client_encoding" if matches!(lower.as_str(), "utf8" | "utf-8") => "UTF8".into(),
            "datestyle" if matches!(lower.as_str(), "iso" | "iso, mdy") => "ISO, MDY".into(),
            "standard_conforming_strings" if lower == "on" => lower,
            "extra_float_digits" if matches!(lower.as_str(), "1" | "2" | "3") => lower,
            "client_min_messages" if matches!(lower.as_str(), "warning" | "notice" | "error") => {
                lower
            }
            _ => {
                return Err(Fault::unsupported(format!(
                    "unsupported setting or value for {key}"
                )));
            }
        };
        self.settings.insert(key, value);
        Ok(())
    }
}
fn no_transaction() -> Fault {
    Fault::new("25P01", "no transaction in progress")
}
fn defaults() -> Settings {
    [
        ("server_version", "16.0 (Atoll)"),
        ("server_version_num", "160000"),
        ("client_encoding", "UTF8"),
        ("server_encoding", "UTF8"),
        ("standard_conforming_strings", "on"),
        ("datestyle", "ISO, MDY"),
        ("timezone", "UTC"),
        ("integer_datetimes", "on"),
        ("search_path", "public"),
        ("transaction_isolation", "serializable"),
        ("statement_timeout", "0"),
        ("application_name", ""),
        ("extra_float_digits", "1"),
        ("client_min_messages", "notice"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect()
}
