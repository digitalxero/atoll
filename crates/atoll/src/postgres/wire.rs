use super::*;
use crate::{
    error::Result as DbResult,
    schema::{Cell, MAX_RESULT, Row},
    sql::{CopyFormat, CopyPlan, Prepared, QueryResult, Signal},
};
use bytes::Bytes;
use pgwire::messages::{
    copy::{CopyData, CopyDone, CopyInResponse, CopyOutResponse},
    data::{NoData, ParameterDescription},
    extendedquery::{
        Bind, BindComplete, Close, CloseComplete, Describe, Execute, Parse, ParseComplete,
        PortalSuspended,
    },
    response::{
        CommandComplete, EmptyQueryResponse, NotificationResponse, ReadyForQuery, TransactionStatus,
    },
};
use std::collections::{HashMap, HashSet, VecDeque};

struct Bound {
    plan: Option<Prepared>,
    oids: Vec<u32>,
    bytes: usize,
}
struct Portal {
    statement: Arc<Bound>,
    args: Vec<Cell>,
    formats: Vec<i16>,
    execution: Option<Execution>,
    complete: bool,
}
struct Execution {
    tag: String,
    rows: VecDeque<Row>,
}
pub(super) struct Connection {
    shared: Arc<Shared>,
    socket: Socket,
    session: Session,
    identity: Cancel,
    statements: HashMap<String, Arc<Bound>>,
    portals: HashMap<String, Portal>,
    channels: HashSet<String>,
    notifications: broadcast::Receiver<Notification>,
    implicit: bool,
    awaiting_sync: bool,
}
fn protocol(message: &str) -> Fault {
    Fault::new("08P01", message)
}
fn missing_statement() -> Fault {
    Fault::new("26000", "unknown prepared statement")
}
fn missing_portal() -> Fault {
    Fault::new("34000", "unknown portal")
}
fn cancelled() -> Fault {
    Fault::new("57014", "statement cancelled")
}
fn name(id: Option<&String>) -> &str {
    id.map_or("", String::as_str)
}

impl Connection {
    pub fn new(shared: Arc<Shared>, socket: Socket, session: Session, identity: Cancel) -> Self {
        let notifications = shared.notifications.subscribe();
        Self {
            shared,
            socket,
            session,
            identity,
            statements: HashMap::new(),
            portals: HashMap::new(),
            channels: HashSet::new(),
            notifications,
            implicit: false,
            awaiting_sync: false,
        }
    }
    async fn ready(&mut self) -> Result<()> {
        let status = if self.session.failed() {
            TransactionStatus::Error
        } else if self.session.in_transaction() {
            TransactionStatus::Transaction
        } else {
            TransactionStatus::Idle
        };
        if status == TransactionStatus::Idle {
            self.portals.clear();
        }
        self.socket
            .send(Back::ReadyForQuery(ReadyForQuery::new(status)))
            .await?;
        Ok(())
    }
    async fn complete(&mut self, tag: String) -> Result<()> {
        self.socket
            .feed(Back::CommandComplete(CommandComplete::new(tag)))
            .await?;
        Ok(())
    }
    async fn output(&mut self, result: QueryResult) -> Result<()> {
        if !result.fields.is_empty() {
            self.socket
                .feed(Back::RowDescription(types::describe(&result.fields, &[])))
                .await?;
            for row in result.rows {
                self.socket
                    .feed(Back::DataRow(types::data(&result.fields, &row, &[])?))
                    .await?;
            }
        }
        self.complete(result.tag).await
    }
    fn publish_signals(&mut self) {
        for signal in self.session.take_signals() {
            match signal {
                Signal::Listen(channel) => {
                    self.channels.insert(channel);
                }
                Signal::Unlisten(channel) if channel == "*" => self.channels.clear(),
                Signal::Unlisten(channel) => {
                    self.channels.remove(&channel);
                }
                Signal::Notify(channel, payload) => {
                    let _ = self
                        .shared
                        .notifications
                        .send((self.identity.0, channel, payload));
                }
                Signal::Discard => {
                    self.channels.clear();
                    self.statements.clear();
                    self.portals.clear();
                }
            }
        }
    }
    async fn committed(&mut self) -> Result<()> {
        if self.implicit {
            self.implicit = false;
            self.session.commit().await?;
        }
        self.publish_signals();
        Ok(())
    }
    fn transaction(&mut self, plan: &Prepared, grouped: bool) {
        if plan.transaction_control() {
            self.implicit = false;
        } else if grouped
            && !self.session.in_transaction()
            && plan.operation() != "postgres.transaction"
        {
            self.session.begin(false);
            self.implicit = true;
        }
    }
    async fn query(&mut self, sql: &str) -> Result<()> {
        self.statements.remove("");
        self.portals.remove("");
        let statements = Session::parse(sql)?;
        let grouped = statements.len() > 1;
        if statements.is_empty() {
            self.socket
                .feed(Back::EmptyQueryResponse(EmptyQueryResponse::new()))
                .await?;
        }
        for stmt in statements {
            if let sqlparser::ast::Statement::Deallocate { name: n, .. } = &stmt {
                if n.value.eq_ignore_ascii_case("all") {
                    self.statements.clear();
                } else if self.statements.remove(&n.value).is_none() {
                    return Err(missing_statement().into());
                }
                self.complete("DEALLOCATE".into()).await?;
                continue;
            }
            let plan = self.session.prepare(stmt, vec![]).await?;
            if !plan.params.is_empty() {
                return Err(
                    Fault::new("42P02", "parameters require extended query binding").into(),
                );
            }
            self.transaction(&plan, grouped);
            let timer = self.shared.stats.begin(plan.operation(), None);
            if let Some(copy) = plan.copy() {
                self.copy(copy, &[]).await?;
            } else {
                let output = self.session.execute(&plan, &[]).await?;
                self.output(output).await?;
            }
            self.publish_signals();
            timer.finish(true);
        }
        self.committed().await?;
        self.ready().await
    }
    async fn parse(&mut self, msg: Parse) -> Result<()> {
        let key = msg.name.unwrap_or_default();
        if !key.is_empty() && self.statements.contains_key(&key) {
            return Err(Fault::new("42P05", "duplicate prepared statement").into());
        }
        if self.statements.len() >= 1024
            || self.statements.values().map(|s| s.bytes).sum::<usize>() + msg.query.len()
                > MAX_RESULT
        {
            return Err(Fault::too_large().into());
        }
        let mut statements = Session::parse(&msg.query)?;
        if statements.len() > 1 {
            return Err(Fault::syntax("a prepared statement may contain only one command").into());
        }
        let mut oids = msg.type_oids;
        let plan = if let Some(stmt) = statements.pop() {
            let hints = oids
                .iter()
                .map(|oid| types::input_type(*oid))
                .collect::<DbResult<Vec<_>>>()?;
            let plan = self.session.prepare(stmt, hints).await?;
            oids.resize(plan.params.len(), 0);
            for (oid, kind) in oids.iter_mut().zip(&plan.params) {
                if matches!(*oid, 0 | 705) {
                    *oid = types::pg_type(*kind).oid();
                }
            }
            Some(plan)
        } else {
            None
        };
        self.statements.insert(
            key,
            Arc::new(Bound {
                plan,
                oids,
                bytes: msg.query.len(),
            }),
        );
        self.socket
            .feed(Back::ParseComplete(ParseComplete::new()))
            .await?;
        Ok(())
    }
    async fn bind(&mut self, msg: Bind) -> Result<()> {
        let key = msg.portal_name.unwrap_or_default();
        if !key.is_empty() && self.portals.contains_key(&key) {
            return Err(Fault::new("42P03", "duplicate portal").into());
        }
        if self.portals.len() >= 256 {
            return Err(Fault::too_large().into());
        }
        let statement = self
            .statements
            .get(name(msg.statement_name.as_ref()))
            .cloned()
            .ok_or_else(missing_statement)?;
        let plan = statement.plan.as_ref();
        let params = plan.map_or(&[][..], |p| p.params.as_slice());
        if msg.parameters.len() != params.len() {
            return Err(protocol("wrong parameter count").into());
        }
        let codes = types::formats(&msg.parameter_format_codes, params.len())?;
        let formats = types::formats(
            &msg.result_column_format_codes,
            plan.map_or(0, |p| p.fields.len()),
        )?;
        let args = msg
            .parameters
            .iter()
            .enumerate()
            .map(|(i, value)| {
                types::decode(
                    params[i],
                    value.as_deref(),
                    codes[i] == 1,
                    statement.oids[i],
                )
            })
            .collect::<DbResult<Vec<_>>>()?;
        self.portals.insert(
            key,
            Portal {
                statement,
                args,
                formats,
                execution: None,
                complete: false,
            },
        );
        self.socket
            .feed(Back::BindComplete(BindComplete::new()))
            .await?;
        Ok(())
    }
    async fn describe(&mut self, msg: Describe) -> Result<()> {
        let key = name(msg.name.as_ref());
        let (statement, codes) = match msg.target_type {
            b'S' => {
                let bound = self.statements.get(key).ok_or_else(missing_statement)?;
                self.socket
                    .feed(Back::ParameterDescription(ParameterDescription::new(
                        bound.oids.clone(),
                    )))
                    .await?;
                (bound, &[][..])
            }
            b'P' => {
                let portal = self.portals.get(key).ok_or_else(missing_portal)?;
                (&portal.statement, portal.formats.as_slice())
            }
            _ => return Err(protocol("expected statement or portal").into()),
        };
        let fields = statement
            .plan
            .as_ref()
            .map_or(&[][..], |p| p.fields.as_slice());
        let desc = if fields.is_empty() {
            Back::NoData(NoData::new())
        } else {
            Back::RowDescription(types::describe(fields, codes))
        };
        self.socket.feed(desc).await?;
        Ok(())
    }
    async fn execute(&mut self, msg: Execute) -> Result<()> {
        if msg.max_rows < 0 {
            return Err(protocol("negative row limit").into());
        }
        let name = msg.name.unwrap_or_default();
        let mut portal = self.portals.remove(&name).ok_or_else(missing_portal)?;
        let Some(plan) = portal.statement.plan.as_ref() else {
            self.socket
                .feed(Back::EmptyQueryResponse(EmptyQueryResponse::new()))
                .await?;
            self.portals.insert(name, portal);
            return Ok(());
        };
        if portal.complete {
            return Err(Fault::new("55000", "portal already completed").into());
        }
        let timer = self.shared.stats.begin(plan.operation(), None);
        if portal.execution.is_none() {
            self.transaction(plan, true);
            if let Some(copy) = plan.copy() {
                self.copy(copy, &portal.args).await?;
                portal.complete = true;
            } else {
                let output = self.session.execute(plan, &portal.args).await?;
                if output.fields != plan.fields {
                    return Err(Fault::new("0A000", "cached plan changed result type").into());
                }
                portal.execution = Some(Execution {
                    tag: output.tag,
                    rows: output.rows.into(),
                });
            }
        }
        if let Some(result) = &mut portal.execution {
            let count = if msg.max_rows == 0 {
                result.rows.len()
            } else {
                (msg.max_rows as usize).min(result.rows.len())
            };
            for row in result.rows.drain(..count) {
                self.socket
                    .feed(Back::DataRow(types::data(
                        &plan.fields,
                        &row,
                        &portal.formats,
                    )?))
                    .await?;
            }
            if result.rows.is_empty() {
                portal.complete = true;
                self.complete(std::mem::take(&mut result.tag)).await?;
            } else {
                self.socket
                    .feed(Back::PortalSuspended(PortalSuspended::new()))
                    .await?;
            }
        }
        self.portals.insert(name, portal);
        self.publish_signals();
        timer.finish(true);
        Ok(())
    }
    async fn close(&mut self, msg: Close) -> Result<()> {
        let key = name(msg.name.as_ref());
        match msg.target_type {
            b'S' => {
                if let Some(stmt) = self.statements.remove(key) {
                    self.portals
                        .retain(|_, p| !Arc::ptr_eq(&p.statement, &stmt));
                }
            }
            b'P' => {
                self.portals.remove(key);
            }
            _ => return Err(protocol("expected statement or portal").into()),
        }
        self.socket
            .feed(Back::CloseComplete(CloseComplete::new()))
            .await?;
        Ok(())
    }

    async fn copy(&mut self, plan: &CopyPlan, args: &[Cell]) -> Result<()> {
        let count = plan.columns.len() as i16;
        let format = i8::from(plan.format == CopyFormat::Binary);
        let codes = vec![i16::from(format); plan.columns.len()];
        let affected = if plan.input {
            self.socket
                .send(Back::CopyInResponse(CopyInResponse::new(
                    format, count, codes,
                )))
                .await?;
            let mut buf = BytesMut::new();
            loop {
                match self.socket.next().await.transpose()? {
                    Some(Frame::Standard(Front::CopyData(data))) => {
                        if buf.len() + data.data.len() > MAX_COMMAND {
                            return Err(Fault::too_large().into());
                        }
                        buf.extend_from_slice(&data.data);
                    }
                    Some(Frame::Standard(Front::CopyFail(_))) => return Err(cancelled().into()),
                    Some(Frame::Standard(Front::CopyDone(_))) => break,
                    Some(Frame::Standard(Front::Flush(_) | Front::Sync(_))) => continue,
                    _ => return Err(protocol("incomplete COPY FROM STDIN").into()),
                }
            }
            let rows = copy::rows(plan, &buf)?;
            drop(buf);
            self.session.copy_in(plan, rows).await?
        } else {
            let rows = self.session.copy_out(plan, args).await?;
            self.socket
                .send(Back::CopyOutResponse(CopyOutResponse::new(
                    format, count, codes,
                )))
                .await?;
            if let Some(header) = copy::header(plan) {
                self.socket
                    .feed(Back::CopyData(CopyData::new(header)))
                    .await?;
            }
            let count = rows.len();
            for row in rows {
                self.socket
                    .feed(Back::CopyData(CopyData::new(copy::record(plan, &row)?)))
                    .await?;
            }
            if format == 1 {
                self.socket
                    .feed(Back::CopyData(CopyData::new(Bytes::from_static(
                        b"\xff\xff",
                    ))))
                    .await?;
            }
            self.socket.feed(Back::CopyDone(CopyDone::new())).await?;
            count as u64
        };
        self.complete(format!("COPY {affected}")).await
    }
    async fn dispatch(&mut self, frame: Frame) -> Result<()> {
        let msg = match frame {
            Frame::Standard(msg) => msg,
            Frame::Function(data) => {
                let timer = self.shared.stats.begin("postgres.read", None);
                let response = fastpath::invoke(&mut self.session, &data).await?;
                self.committed().await?;
                self.socket.write_buffer_mut().extend_from_slice(&response);
                timer.finish(true);
                return self.ready().await;
            }
        };
        match msg {
            Front::Query(q) => self.query(&q.query).await?,
            Front::Parse(p) => self.parse(p).await?,
            Front::Describe(d) => self.describe(d).await?,
            Front::Bind(b) => self.bind(b).await?,
            Front::Execute(e) => self.execute(e).await?,
            Front::Close(c) => self.close(c).await?,
            Front::Sync(_) => {
                self.awaiting_sync = false;
                self.committed().await?;
                self.ready().await?;
            }
            Front::Flush(_) => self.socket.flush().await?,
            Front::CopyData(_) | Front::CopyFail(_) | Front::CopyDone(_) => {}
            _ => return Err(protocol("unexpected frontend message").into()),
        }
        Ok(())
    }
    async fn run_one(&mut self, msg: Frame) -> Result<()> {
        let extended = matches!(&msg, Frame::Standard(m) if m.is_extended_query() && !matches!(m, Front::Sync(_)));
        let cancellable = matches!(
            msg,
            Frame::Function(_) | Frame::Standard(Front::Query(_) | Front::Execute(_))
        );
        let limit = self
            .session
            .statement_timeout()
            .unwrap_or(Duration::from_secs(300));
        let mut cancels = self.shared.cancels.subscribe();
        let identity = self.identity.clone();
        let cancel = async move {
            loop {
                match cancels.recv().await {
                    Ok((pid, key)) if identity.0 == pid && identity.1.eq_value(&key) => break,
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => continue,
                }
            }
        };
        let result = tokio::select! {
            _=cancel,if cancellable=>Err(cancelled().into()),
            _=tokio::time::sleep(limit),if cancellable=>Err(Fault::new("57014","statement timeout").into()),
            result=self.dispatch(msg)=>result,
        };
        if let Err(error) = result {
            let Ok(fault) = error.downcast::<Fault>() else {
                return Err(anyhow::anyhow!("SQL connection failed"));
            };
            if self.implicit {
                self.implicit = false;
                self.session.rollback();
            } else {
                self.session.fail();
            }
            self.socket.send(report("ERROR", fault)).await?;
            if extended {
                self.awaiting_sync = true
            } else {
                self.ready().await?;
            }
        }
        Ok(())
    }
    pub async fn run(mut self) -> Result<()> {
        loop {
            tokio::select! {
                next=self.socket.next()=>{
                    let Some(message)=next else{break};
                    let Ok(message)=message else{
                        self.socket.send(report("FATAL",protocol("invalid frontend frame"))).await?;
                        break
                    };
                    if matches!(message,Frame::Standard(Front::Terminate(_))){break}
                    if self.awaiting_sync&&!matches!(message,Frame::Standard(Front::Sync(_))){continue}
                    self.run_one(message).await?;
                }
                event=self.notifications.recv(),if !self.session.in_transaction()&&!self.channels.is_empty()&&!self.awaiting_sync=>{
                    match event{
                        Ok((pid,channel,payload)) if self.channels.contains(&channel)=>{
                            self.socket.send(Back::NotificationResponse(NotificationResponse::new(pid,channel,payload))).await?;
                        }
                        Err(broadcast::error::RecvError::Lagged(_))=>{
                            self.socket.send(report("FATAL",Fault::new("54000","notification queue overflow"))).await?;
                            break
                        }
                        _=>{}
                    }
                }
            }
        }
        Ok(())
    }
}
